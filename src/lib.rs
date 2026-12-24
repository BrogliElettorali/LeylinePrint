use std::{
    collections::HashMap,
    fs,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};

use image::DynamicImage;
use printpdf::{Color, Image, ImageTransform, Mm, PdfDocument, Rect, Rgb, path::PaintMode};

const UA: &str = "leylineprint/0.1 (personal proxy printing tool)";

/// Shared HTTP client so TLS sessions and keep-alive connections are reused
/// across search, printings, and parallel image downloads.
static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into()
});

static LAST_SEARCH_CALL: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));
static AUTOCOMPLETE_CACHE: LazyLock<Mutex<HashMap<String, Vec<String>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static TOKEN_CACHE: LazyLock<Mutex<HashMap<String, Vec<TokenHit>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PRINTINGS_CACHE: LazyLock<Mutex<HashMap<String, Vec<PrintingInfo>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Respect Scryfall's 10 req/s guideline on `/cards/search` without sleeping
/// when enough time has already elapsed since the previous call.
fn rate_limit_search() {
    let min_gap = Duration::from_millis(110);
    let mut last = LAST_SEARCH_CALL.lock().unwrap();
    if let Some(prev) = *last {
        let elapsed = prev.elapsed();
        if elapsed < min_gap {
            sleep(min_gap - elapsed);
        }
    }
    *last = Some(Instant::now());
}

fn map_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(404) => "not found on Scryfall".to_string(),
        other => other.to_string(),
    }
}

fn get_json(url: &str, key: &str, value: &str) -> Result<serde_json::Value, String> {
    let mut body = HTTP
        .get(url)
        .header("User-Agent", UA)
        .query(key, value)
        .call()
        .map_err(map_err)?
        .into_body();
    let text = body.read_to_string().map_err(map_err)?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Resolve a name to one card: latest printing, or the one from `set`/`coll` if given.
pub fn resolve(
    name: &str,
    set: Option<&str>,
    coll: Option<&str>,
) -> Result<serde_json::Value, String> {
    let card = get_json("https://api.scryfall.com/cards/named", "exact", name)?;
    let result = match (set, coll) {
        (None, _) => card,
        (Some(_), _) => {
            sleep(Duration::from_millis(550)); // /cards/search: 2 req/s max
            let oracle_id = card["oracle_id"].as_str().ok_or("bad Scryfall response")?;
            let list = get_json(
                "https://api.scryfall.com/cards/search",
                "q",
                &format!("oracleid:{oracle_id} unique:prints"),
            )?;
            list["data"]
                .as_array()
                .ok_or("bad Scryfall response")?
                .iter()
                .find(|c| {
                    c["set"].as_str() == set
                        && coll.map_or(true, |k| c["collector_number"].as_str() == Some(k))
                })
                .cloned()
                .ok_or_else(|| match (set, coll) {
                    (Some(code), Some(k)) => format!("no printing '{code}#{k}'"),
                    (Some(code), None) => format!("no printing in set '{code}'"),
                    (None, _) => unreachable!(),
                })?
        }
    };
    sleep(Duration::from_millis(550));
    Ok(result)
}

/// Type-ahead card names (Scryfall autocomplete), cached in memory.
pub fn autocomplete(q: &str) -> Result<Vec<String>, String> {
    let key = q.trim().to_ascii_lowercase();
    if let Some(cached) = AUTOCOMPLETE_CACHE.lock().unwrap().get(&key).cloned() {
        return Ok(cached);
    }
    let list = get_json("https://api.scryfall.com/cards/autocomplete", "q", q)?;
    let out: Vec<String> = list["data"]
        .as_array()
        .ok_or("bad Scryfall response")?
        .iter()
        .filter_map(|v| v.as_str())
        .map(String::from)
        .collect();
    AUTOCOMPLETE_CACHE.lock().unwrap().insert(key, out.clone());
    Ok(out)
}

/// Artist credit(s) of a card JSON: a plain string, or an array for split cards.
fn artist_names(c: &serde_json::Value) -> String {
    match &c["artist"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

/// One token from the type:token search: name, power/toughness and colours.
#[derive(Debug, Clone)]
pub struct TokenHit {
    pub name: String,
    pub pt: String,
    /// Colour identity as letters joined by "/" ("W", "R/W"), empty when colourless.
    pub colors: String,
    /// Scryfall oracle id, so distinct same-name tokens stay distinguishable.
    pub oracle: String,
}

/// Search tokens by name via /cards/search (type:token), one row per token.
pub fn token_search(q: &str) -> Result<Vec<TokenHit>, String> {
    // Words that are prefixes of "token" (to, tok, toke, token…) act as the
    // type marker, not as name text: "elephant tok" finds Elephant tokens and
    // a bare "tok" lists every paper token.
    let text: Vec<&str> = q
        .split_whitespace()
        .filter(|w| !("token".starts_with(&w.to_ascii_lowercase()) && !w.is_empty()))
        .collect();
    let text = text.join(" ");
    let query = if text.is_empty() {
        "type:token (game:paper)".to_string()
    } else {
        format!("{text} type:token (game:paper)")
    };
    let cache_key = query.to_ascii_lowercase();
    if let Some(cached) = TOKEN_CACHE.lock().unwrap().get(&cache_key).cloned() {
        return Ok(cached);
    }
    rate_limit_search();
    let list = get_json("https://api.scryfall.com/cards/search", "q", &query)?;
    let mut out: Vec<TokenHit> = Vec::new();
    for c in list["data"].as_array().ok_or("bad Scryfall response")? {
        // double-faced tokens keep their stats and colours on the face
        let face = c
            .get("card_faces")
            .and_then(|f| f.as_array())
            .and_then(|a| a.first().cloned())
            .unwrap_or_else(|| c.clone());
        let name = c["name"].as_str().unwrap_or("?").to_string();
        let pt = format!(
            "{}/{}",
            face["power"].as_str().unwrap_or("?"),
            face["toughness"].as_str().unwrap_or("?")
        );
        let ident: Vec<&str> = face["colors"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let ident: Vec<&str> = if ident.is_empty() {
            c["color_identity"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default()
        } else {
            ident
        };
        let colors = ident.join("/");
        // collapse reprints of the same token, but keep distinct tokens that
        // share a name (e.g. a 3/3 and a 5/5 Elephant)
        if out
            .iter()
            .any(|h: &TokenHit| h.name == name && h.pt == pt && h.colors == colors)
        {
            continue;
        }
        out.push(TokenHit {
            name,
            pt,
            colors,
            oracle: c["oracle_id"].as_str().unwrap_or("?").to_string(),
        });
    }
    TOKEN_CACHE.lock().unwrap().insert(cache_key, out.clone());
    Ok(out)
}

/// One printing/version of a card.
#[derive(Debug, Clone)]
pub struct PrintingInfo {
    pub set: String,
    pub set_name: String,
    pub coll: String,
    pub artist: String,
    /// URL of the small-size art image, for fast thumbnail strips.
    pub thumb: String,
    /// URL of the normal-size art image, for larger hover previews.
    pub preview: String,
    /// Release year of this printing (0 when Scryfall omits the date).
    pub year: u32,
}

fn parse_printings_list(list: &serde_json::Value) -> Result<Vec<PrintingInfo>, String> {
    let mut out = Vec::new();
    for c in list["data"].as_array().ok_or("bad Scryfall response")? {
        let thumbs = c
            .get("image_uris")
            .or_else(|| c["card_faces"][0].get("image_uris"));
        let normal = thumbs
            .and_then(|u| u["normal"].as_str())
            .unwrap_or("")
            .to_string();
        let small = thumbs
            .and_then(|u| u["small"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| normal.clone());
        out.push(PrintingInfo {
            set: c["set"].as_str().unwrap_or("?").to_string(),
            set_name: c["set_name"].as_str().unwrap_or("?").to_string(),
            coll: c["collector_number"].as_str().unwrap_or("?").to_string(),
            artist: artist_names(c),
            thumb: small,
            preview: normal,
            year: c["released_at"]
                .as_str()
                .and_then(|d| d.get(..4))
                .and_then(|y| y.parse().ok())
                .unwrap_or(0),
        });
    }
    // newest first, collector number as tie-breaker; done once here so the UI
    // never re-sorts per frame
    sort_printings(&mut out);
    Ok(out)
}

/// All printings of a card (unique art), fetched in one search request when
/// possible and cached in memory.
pub fn printings(name: &str) -> Result<Vec<PrintingInfo>, String> {
    let key = format!("name:{}", name.trim().to_ascii_lowercase());
    if let Some(cached) = PRINTINGS_CACHE.lock().unwrap().get(&key).cloned() {
        return Ok(cached);
    }
    rate_limit_search();
    let escaped = name.replace('"', "\\\"");
    if let Ok(list) = get_json(
        "https://api.scryfall.com/cards/search",
        "q",
        &format!("!\"{escaped}\" unique:prints"),
    ) {
        if let Ok(out) = parse_printings_list(&list) {
            PRINTINGS_CACHE.lock().unwrap().insert(key, out.clone());
            return Ok(out);
        }
    }
    let card = get_json("https://api.scryfall.com/cards/named", "exact", name)?;
    let oracle_id = card["oracle_id"].as_str().ok_or("bad Scryfall response")?;
    let out = printings_by_oracle(oracle_id)?;
    PRINTINGS_CACHE.lock().unwrap().insert(key, out.clone());
    Ok(out)
}

/// Printings of one oracle id (unique art), newest first.
pub fn printings_by_oracle(oracle_id: &str) -> Result<Vec<PrintingInfo>, String> {
    let key = format!("oracle:{oracle_id}");
    if let Some(cached) = PRINTINGS_CACHE.lock().unwrap().get(&key).cloned() {
        return Ok(cached);
    }
    rate_limit_search();
    let list = get_json(
        "https://api.scryfall.com/cards/search",
        "q",
        &format!("oracleid:{oracle_id} unique:prints"),
    )?;
    let out = parse_printings_list(&list)?;
    PRINTINGS_CACHE.lock().unwrap().insert(key, out.clone());
    Ok(out)
}

/// Newest release year first, collector number as tie-breaker.
pub fn sort_printings(v: &mut [PrintingInfo]) {
    v.sort_by(|a, b| b.year.cmp(&a.year).then(a.coll.cmp(&b.coll)));
}

/// Front-face image URL + card id (handles double-faced cards).
pub fn card_image(card: &serde_json::Value) -> Result<(String, String), String> {
    let uris = card
        .get("image_uris")
        .or_else(|| card["card_faces"][0].get("image_uris"))
        .ok_or("card has no image")?;
    let id = card["id"].as_str().ok_or("card has no id")?.to_string();
    let uri = uris["png"].as_str().ok_or("no png image")?.to_string();
    Ok((id, uri))
}

/// (image id, png uri) for every distinct face of the card — double-faced
/// cards yield two entries, front first. Faces sharing an image are merged.
pub fn card_faces(card: &serde_json::Value) -> Result<Vec<(String, String)>, String> {
    let Some(faces) = card.get("card_faces").and_then(|f| f.as_array()) else {
        return card_image(card).map(|x| vec![x]);
    };
    let mut out = Vec::new();
    for face in faces {
        let Some(uri) = face["image_uris"]["png"].as_str() else {
            continue;
        };
        // faces often lack an id; illustration_id is the stable per-face key
        let id = match face["illustration_id"]
            .as_str()
            .or_else(|| face["id"].as_str())
        {
            Some(id) => id.to_string(),
            None => {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                uri.hash(&mut h);
                format!("face-{:016x}", h.finish())
            }
        };
        let uri = uri.to_string();
        if !out.iter().any(|(i, _)| *i == id) {
            out.push((id, uri));
        }
    }
    if out.is_empty() {
        return card_image(card).map(|x| vec![x]);
    }
    Ok(out)
}

/// Absolute, user-writable cache dir, independent of the process CWD.
/// `cargo run` runs from the repo root, but a Dock-launched .app has CWD `/`,
/// so a relative `cache/` failed there (EACCES creating `/cache`) and every
/// uncached download — thumbnails, previews, sheet cards — errored out.
fn cache_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("leylineprint").join("cache");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Library/Caches/com.leylineprint.app");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            return PathBuf::from(xdg).join("leylineprint");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".cache").join("leylineprint");
        }
    }
    std::env::temp_dir().join("leylineprint-cache")
}

/// Download with local cache; returns (bytes, card id).
pub fn download(id: &str, uri: &str) -> Result<(Vec<u8>, String), String> {
    let dir = cache_dir();
    let cache = dir.join(format!("{id}.png"));
    if cache.exists() {
        return Ok((fs::read(&cache).map_err(|e| e.to_string())?, id.to_string()));
    }
    let buf = HTTP
        .get(uri)
        .header("User-Agent", UA)
        .call()
        .map_err(map_err)?
        .into_body()
        .read_to_vec()
        .map_err(map_err)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(&cache, &buf).map_err(|e| e.to_string())?;
    Ok((buf, id.to_string()))
}

fn ci_eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Pick the first unused card matching a (name, set, coll) request line.
fn take_match(
    item: &(String, Option<String>, Option<String>),
    cards: &mut Vec<serde_json::Value>,
) -> Option<serde_json::Value> {
    let (name, set, coll) = item;
    let pos = cards.iter().position(|c| {
        let card_name = c["name"].as_str().unwrap_or("");
        match (set, coll) {
            (Some(s), Some(k)) => {
                ci_eq(card_name, name)
                    && c["set"].as_str() == Some(s.as_str())
                    && c["collector_number"]
                        .as_str()
                        .is_some_and(|a| a.eq_ignore_ascii_case(k))
            }
            (Some(s), None) => ci_eq(card_name, name) && c["set"].as_str() == Some(s.as_str()),
            _ => ci_eq(card_name, name),
        }
    })?;
    Some(cards.remove(pos))
}

/// Resolve many (name, set, coll) lines with batched /cards/collection requests
/// (max 75 identifiers per request). Cards whose exact printing isn't found are
/// retried by name alone (latest printing). One result per input line, in order.
pub fn resolve_batch(
    items: &[(String, Option<String>, Option<String>)],
) -> Result<Vec<Result<serde_json::Value, String>>, String> {
    let mut out: Vec<Result<serde_json::Value, String>> =
        items.iter().map(|_| Err(String::new())).collect();

    // pass 1: exact request (name / name+set / set+coll)
    for (start, chunk) in items.chunks(75).enumerate() {
        let idx_range = start * 75..;
        let identifiers: Vec<serde_json::Value> = chunk
            .iter()
            .map(|(name, set, coll)| match (set, coll) {
                (Some(s), Some(k)) => serde_json::json!({ "set": s, "collector_number": k }),
                (Some(s), None) => serde_json::json!({ "name": name, "set": s }),
                _ => serde_json::json!({ "name": name }),
            })
            .collect();
        let mut cards = post_collection(&identifiers)?;
        for (j, item) in chunk.iter().enumerate() {
            let i = idx_range.start + j;
            match take_match(item, &mut cards) {
                Some(card) => out[i] = Ok(card),
                None => {
                    out[i] = Err(match (item.1.as_deref(), item.2.as_deref()) {
                        (Some(s), Some(k)) => format!("no printing '{s}#{k}'"),
                        (Some(s), None) => format!("no printing in set '{s}'"),
                        _ => "not found on Scryfall".to_string(),
                    })
                }
            }
        }
        sleep(Duration::from_millis(550)); // 2 req/s max
    }

    // pass 2: misses that asked for a set/variant fall back to name-only
    let retries: Vec<usize> = (0..out.len())
        .filter(|&i| out[i].is_err() && (items[i].1.is_some() || items[i].2.is_some()))
        .collect();
    for chunk in retries.chunks(75) {
        let identifiers: Vec<serde_json::Value> = chunk
            .iter()
            .map(|&i| serde_json::json!({ "name": items[i].0 }))
            .collect();
        let mut cards = post_collection(&identifiers)?;
        for &i in chunk {
            let name_only = (items[i].0.clone(), None, None);
            if let Some(card) = take_match(&name_only, &mut cards) {
                out[i] = Ok(card);
            }
        }
        sleep(Duration::from_millis(550));
    }

    // pass 3: adventure/DFC names ("Sagu Wildling // Roost Seek") never match a
    // collection name lookup; the named endpoint resolves the short form
    let misses: Vec<usize> = (0..out.len()).filter(|&i| out[i].is_err()).collect();
    for i in misses {
        out[i] = resolve(&items[i].0, None, None);
    }

    Ok(out)
}

fn post_collection(identifiers: &[serde_json::Value]) -> Result<Vec<serde_json::Value>, String> {
    let mut body = ureq::post("https://api.scryfall.com/cards/collection")
        .header("User-Agent", UA)
        .send_json(serde_json::json!({ "identifiers": identifiers }))
        .map_err(map_err)?
        .into_body();
    let text = body.read_to_string().map_err(map_err)?;
    let list: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(list["data"]
        .as_array()
        .ok_or("bad Scryfall response")?
        .clone())
}

/// Resolve a card name and download its image. Returns (png bytes, set code).
pub fn fetch_card(
    name: &str,
    set: Option<&str>,
    coll: Option<&str>,
) -> Result<(Vec<u8>, String), String> {
    let card = resolve(name, set, coll)?;
    let (id, uri) = card_image(&card)?;
    let set_code = card["set"].as_str().unwrap_or("?").to_string();
    download(&id, &uri).map(|(bytes, _id)| (bytes, set_code))
}

/// Scryfall PNGs have transparent rounded corners; flatten onto white for print.
pub fn flatten_on_white(png: &[u8]) -> DynamicImage {
    let rgba = image::load_from_memory(png)
        .expect("decode card png")
        .to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for (x, y, p) in rgba.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        out.put_pixel(
            x,
            y,
            image::Rgb([
                (p[0] as f32 * a + 255.0 * (1.0 - a)) as u8,
                (p[1] as f32 * a + 255.0 * (1.0 - a)) as u8,
                (p[2] as f32 * a + 255.0 * (1.0 - a)) as u8,
            ]),
        );
    }
    DynamicImage::ImageRgb8(out)
}

// ---------- layout ----------

/// Sheet geometry options: portrait 3×3, or landscape with two rows of four
/// upright cards along the long side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetLayout {
    #[default]
    Grid3x3,
    Landscape2x4,
}

impl SheetLayout {
    /// (width, height) in mm.
    pub fn page(self) -> (f32, f32) {
        match self {
            SheetLayout::Grid3x3 => (210.0, 297.0),
            SheetLayout::Landscape2x4 => (297.0, 210.0),
        }
    }
    pub fn cols(self) -> usize {
        match self {
            SheetLayout::Grid3x3 => 3,
            SheetLayout::Landscape2x4 => 4,
        }
    }
    pub fn rows(self) -> usize {
        match self {
            SheetLayout::Grid3x3 => 3,
            SheetLayout::Landscape2x4 => 2,
        }
    }
    pub fn slots(self) -> usize {
        self.cols() * self.rows()
    }
}

const CARD_W: f32 = 63.0;
const CARD_H: f32 = 88.0;
/// Cards are flush: cut lines touch (and share edges) but never overlap.
const GAP: f32 = 0.0;

/// Grid is centered on the page; slot_pos returns the PDF (bottom-left origin)
/// coordinates of slot `slot`'s bottom-left corner, rows filled top to bottom.
pub fn slot_pos(slot: usize, layout: SheetLayout) -> (f32, f32) {
    let (pw, ph) = layout.page();
    let cols = layout.cols() as f32;
    let rows = layout.rows() as f32;
    let x0 = (pw - (cols * CARD_W + (cols - 1.0) * GAP)) / 2.0;
    let y0 = (ph - (rows * CARD_H + (rows - 1.0) * GAP)) / 2.0;
    let col = (slot % layout.cols()) as f32;
    let row = (slot / layout.cols()) as f32; // row 0 = top
    let x = x0 + col * (CARD_W + GAP);
    let y = ph - y0 - CARD_H - row * (CARD_H + GAP);
    (x, y)
}

// ---------- deck list import ----------

#[derive(Debug, Clone, PartialEq)]
pub struct DeckLine {
    pub qty: Option<u32>,
    pub name: String,
    pub set: Option<String>,
    pub coll: Option<String>,
}

/// Minimal RTF → plain text: card names need no styling, just the characters.
pub fn rtf_to_text(input: &str) -> String {
    if !input.trim_start().starts_with("{\\rtf") {
        return input.to_string();
    }
    let mut out = String::new();
    let mut chars = input.chars().peekable();
    let mut depth = 0i32;
    while let Some(c) = chars.next() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '\\' => match chars.peek() {
                Some(&'\n') => {
                    chars.next();
                    if depth == 1 {
                        out.push('\n');
                    }
                }
                Some(&'{') | Some(&'}') | Some(&'\\') => {
                    let esc = chars.next().unwrap();
                    if depth == 1 {
                        out.push(esc);
                    }
                }
                Some(&'\'') => {
                    chars.next();
                    let hex: String = chars.by_ref().take(2).collect();
                    if depth == 1 {
                        if let Ok(b) = u8::from_str_radix(&hex, 16) {
                            out.push(b as char); // latin-1, good enough for card names
                        }
                    }
                }
                Some(&c2) if c2.is_alphabetic() => {
                    chars.next();
                    let mut word = String::new();
                    while let Some(&c2) = chars.peek() {
                        if c2.is_alphanumeric() {
                            word.push(chars.next().unwrap());
                        } else {
                            break;
                        }
                    }
                    if chars.peek() == Some(&' ') {
                        chars.next(); // one space terminates a control word
                    }
                    if word == "par" && depth == 1 {
                        out.push('\n');
                    }
                }
                _ => {
                    chars.next();
                }
            },
            _ => {
                if depth == 1 {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// Section headers in deck exports (Moxfield & co.) — lines containing one of
/// these words as a standalone token are not cards.
fn is_section_header(line: &str) -> bool {
    line.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        matches!(
            w.to_lowercase().as_str(),
            "deck" | "sideboard" | "commander" | "about"
        )
    })
}

/// Parse deck-list lines: "[4x ]Name[(SET)[ #168]]", split cards keep the front face.
pub fn parse_deck_lines(text: &str) -> Vec<DeckLine> {
    rtf_to_text(text)
        .lines()
        .filter_map(parse_deck_line)
        .collect()
}

/// Collector numbers may carry letters (promo "6p"), dashes ("A25-134") —
/// but must contain at least one digit so plain name words aren't eaten.
fn coll_token(t: &str) -> bool {
    !t.is_empty()
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && t.chars().any(|c| c.is_ascii_digit())
}

fn parse_deck_line(line: &str) -> Option<DeckLine> {
    let line = line.trim();
    if line.is_empty() || is_section_header(line) {
        return None;
    }
    // strip foil/alias decorations: "★" characters and *F*-style tokens
    let unstarred: String = line.replace('★', " ");
    let cleaned: Vec<&str> = unstarred
        .split_whitespace()
        .filter(|w| !(w.starts_with('*') && w.ends_with('*') && w.len() > 1))
        .collect();
    let mut rest: String = cleaned.join(" ");
    // leading quantity: "4 " or "4x "
    let mut qty = None;
    if let Some(end) = rest.find(char::is_whitespace) {
        let (head, tail) = rest.split_at(end);
        let head = head.trim_end_matches(['x', 'X']);
        if !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()) {
            qty = head.parse().ok();
            rest = tail.trim_start().to_string();
        }
    }
    // trailing collector number, then (SET) — format is "Name (SET) 6p"
    let mut coll = None;
    if let Some(sp) = rest.rfind(char::is_whitespace) {
        let (name_part, num) = rest.split_at(sp);
        let num = num.trim_start();
        if coll_token(num) {
            coll = Some(num.to_string());
            rest = name_part.trim_end().to_string();
        }
    }
    let mut set = None;
    if rest.len() > 2 && rest.ends_with(')') {
        if let Some(open) = rest.rfind('(') {
            let inner = &rest[open + 1..rest.len() - 1];
            if !inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric()) {
                set = Some(inner.to_lowercase());
                rest = rest[..open].trim_end().to_string();
            }
        }
    }
    // split / double-faced cards: keep both faces, Scryfall-style "A // B"
    for sep in [" // ", " / "] {
        if let Some(pos) = rest.find(sep) {
            rest = format!(
                "{} // {}",
                rest[..pos].trim_end(),
                rest[pos + sep.len()..].trim()
            );
            break;
        }
    }
    Some(DeckLine {
        qty,
        name: rest,
        set,
        coll,
    })
}

// ---------- MPC Fill community art ----------

const MPC_BASE: &str = "https://mpcfill.com";
/// CDN in front of the Google Drive sources: `small`/`large` thumbnails and
/// `full` for the original file.
const MPC_CDN: &str = "https://cdn.mpcautofill.com/images/google_drive";

/// MPC Fill files run to tens of MB, so downloads get their own, longer-lived
/// client than the 15s shared one.
static MPC_HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
});

static MPC_SOURCES_CACHE: LazyLock<Mutex<Option<Vec<(u32, bool)>>>> =
    LazyLock::new(|| Mutex::new(None));
static MPC_SEARCH_CACHE: LazyLock<Mutex<HashMap<String, Vec<MpcHit>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// One artwork file in the MPC Fill database.
#[derive(Debug, Clone)]
pub struct MpcHit {
    pub name: String,
    pub source: String,
    pub dpi: u32,
    /// Google Drive file id, unique across the whole database.
    pub identifier: String,
    /// Indexed card name the artwork belongs to (mpcfill's `searchq`);
    /// variants like "Counterspell (STA)" share their card's key.
    pub searchq: String,
    /// CDN thumbnail URL (small size).
    pub thumb: String,
    /// CDN URL of the large preview, for the hover card.
    pub large: String,
    /// CDN URL of the original file.
    pub full: String,
}

fn mpc_get(path: &str) -> Result<serde_json::Value, String> {
    let resp = HTTP
        .get(&format!("{MPC_BASE}{path}"))
        .header("User-Agent", UA)
        .call()
        .map_err(map_err)?;
    let text = resp.into_body().read_to_string().map_err(map_err)?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn mpc_post(path: &str, payload: &serde_json::Value) -> Result<serde_json::Value, String> {
    let resp = HTTP
        .post(&format!("{MPC_BASE}{path}"))
        .header("User-Agent", UA)
        .send_json(payload.clone())
        .map_err(map_err)?;
    let text = resp.into_body().read_to_string().map_err(map_err)?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// All source ids with searching enabled, fetched once from the backend.
fn mpc_sources() -> Result<Vec<(u32, bool)>, String> {
    if let Some(cached) = MPC_SOURCES_CACHE.lock().unwrap().clone() {
        return Ok(cached);
    }
    let resp = mpc_get("/2/sources/")?;
    let mut out: Vec<(u32, bool)> = resp["results"]
        .as_object()
        .ok_or("bad MPC Fill sources response")?
        .values()
        .filter_map(|s| s["pk"].as_u64().map(|pk| (pk as u32, true)))
        .collect();
    out.sort_by_key(|(pk, _)| *pk);
    if out.is_empty() {
        return Err("no MPC Fill sources".to_string());
    }
    *MPC_SOURCES_CACHE.lock().unwrap() = Some(out.clone());
    Ok(out)
}

/// Search the MPC Fill art database by name. Mirrors the payload the mpcfill.com
/// frontend sends; `maximumSize` is in megabytes — huge values make the backend's
/// Elasticsearch query fail outright.
pub fn mpcfill_search(q: &str) -> Result<Vec<MpcHit>, String> {
    let q = q.trim();
    let key = q.to_ascii_lowercase();
    if let Some(cached) = MPC_SEARCH_CACHE.lock().unwrap().get(&key).cloned() {
        return Ok(cached);
    }
    let payload = serde_json::json!({
        "sortBy": "nameAscending",
        "query": q,
        "cardTypes": [],
        "pageStart": 0,
        "pageSize": 100,
        "searchSettings": {
            "searchTypeSettings": {"fuzzySearch": true, "filterCardbacks": false},
            "sourceSettings": {"sources": mpc_sources()?},
            "filterSettings": {
                "minimumDPI": 0,
                "maximumDPI": 1500,
                "maximumSize": 30,
                "languages": [],
                "includesTags": [],
                "excludesTags": ["NSFW"]
            }
        }
    });
    let resp = mpc_post("/2/exploreSearch/", &payload)?;
    let mut out = Vec::new();
    for c in resp["cards"].as_array().ok_or("bad MPC Fill response")? {
        let Some(identifier) = c["identifier"].as_str() else {
            continue;
        };
        let name = c["name"].as_str().unwrap_or("?").to_string();
        out.push(MpcHit {
            name: name.clone(),
            source: c["sourceName"]
                .as_str()
                .or_else(|| c["source"].as_str())
                .unwrap_or("?")
                .to_string(),
            dpi: c["dpi"].as_u64().unwrap_or(0) as u32,
            identifier: identifier.to_string(),
            searchq: c["searchq"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| name.to_lowercase()),
            thumb: format!("{MPC_CDN}/small/{identifier}.jpg"),
            large: format!("{MPC_CDN}/large/{identifier}.jpg"),
            full: format!("{MPC_CDN}/full/{identifier}.jpg"),
        });
    }
    MPC_SEARCH_CACHE.lock().unwrap().insert(key, out.clone());
    Ok(out)
}

/// One card in the MPC Fill results: a name with its artwork count.
#[derive(Debug, Clone)]
pub struct MpcGroup {
    /// Group key: the indexed name (`searchq`) shared by all its artworks.
    pub key: String,
    /// Display name of the alphabetically first artwork.
    pub name: String,
    /// How many artworks this card has.
    pub count: usize,
}

/// Group hits by indexed name, in order of first appearance (hits arrive
/// sorted by name, so groups come out alphabetically).
pub fn mpcfill_groups(hits: &[MpcHit]) -> Vec<MpcGroup> {
    let mut out: Vec<MpcGroup> = Vec::new();
    for h in hits {
        match out.iter_mut().find(|g| g.key == h.searchq) {
            Some(g) => g.count += 1,
            None => out.push(MpcGroup {
                key: h.searchq.clone(),
                name: h.name.clone(),
                count: 1,
            }),
        }
    }
    out
}

/// Final card size in inches (bwsinger/mpc-auto-crop); the bleed is
/// 1/8 inch per side.
const MPC_CARD_H_IN: f32 = 3.46457;
const MPC_BLEED_IN: f32 = 0.125;
/// Output height as a fraction of the cropped height (its `--scale` default).
const MPC_TRIM_SCALE: f32 = 0.5;

/// Strip the MPC Fill bleed border, reproducing bwsinger/mpc-auto-crop:
/// crop exactly 1/8 inch off every side (derived from the height), mask
/// the rounded corners (radius 1/8 inch, transparent), then shrink to
/// half height with aspect preserved and a Lanczos filter. The old
/// heuristic margin under-cropped by a few percent, leaving a bleed
/// fringe, and forced a fixed 1490×2080 output.
pub fn mpcfill_trim(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = img.dimensions();
    // 1/8 inch in pixels, from the height (card + bleed)
    let c = ((h as f32 / (MPC_CARD_H_IN + MPC_BLEED_IN)) / 8.0).round() as u32;
    if c == 0 || 2 * c >= w || 2 * c >= h {
        return Err("image too small to trim".to_string());
    }
    let mut img = image::DynamicImage::ImageRgba8(img)
        .crop_imm(c, c, w - 2 * c, h - 2 * c)
        .into_rgba8();
    // rounded-corner mask: opaque inside a rect whose corners are quarter
    // circles of radius c, transparent outside
    let (cw, ch) = img.dimensions();
    let r = c as f32;
    for y in 0..ch {
        for x in 0..cw {
            let cx = (x as f32).clamp(r, cw as f32 - 1.0 - r);
            let cy = (y as f32).clamp(r, ch as f32 - 1.0 - r);
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            img.get_pixel_mut(x, y)[3] = if dx * dx + dy * dy <= r * r {
                255
            } else {
                0
            };
        }
    }
    let target_h = ((ch as f32 * MPC_TRIM_SCALE).round() as u32).max(1);
    let img = image::DynamicImage::ImageRgba8(img).resize(
        u32::MAX,
        target_h,
        image::imageops::FilterType::Lanczos3,
    );
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Download the original file of an MPC Fill hit and trim its bleed border
/// (see `mpcfill_trim`); the trimmed bytes are cached locally.
pub fn mpcfill_download(hit: &MpcHit) -> Result<Vec<u8>, String> {
    // v2: the trim algorithm changed (1/8" crop + rounded mask); old
    // cached crops would otherwise keep being served
    let id = format!("mpc-trim-v2-{}", hit.identifier);
    let dir = cache_dir();
    let cache = dir.join(format!("{id}.png"));
    if cache.exists() {
        return Ok(fs::read(&cache).map_err(|e| e.to_string())?);
    }
    let buf = MPC_HTTP
        .get(&hit.full)
        .header("User-Agent", UA)
        .call()
        .map_err(map_err)?
        .into_body()
        .read_to_vec()
        .map_err(map_err)?;
    let trimmed = mpcfill_trim(&buf)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(&cache, &trimmed).map_err(|e| e.to_string())?;
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dir_is_absolute() {
        // A relative cache/ broke the bundled .app: its CWD is `/`, not the
        // repo root `cargo run` starts from.
        assert!(cache_dir().is_absolute(), "{:?}", cache_dir());
    }

    #[test]
    fn grid_is_centered_and_slots_fit_page() {
        let l = SheetLayout::Grid3x3;
        // flush grid: margins (210 - 189)/2 = 10.5mm horizontally
        assert_eq!(slot_pos(0, l).0, 10.5);
        // top-left slot: y = 297 - 16.5 - 88 = 192.5
        let (_x, y) = slot_pos(0, l);
        assert_eq!(y, 192.5);
        // bottom-right slot sits on the bottom margin (16.5mm)
        let (x, y) = slot_pos(8, l);
        assert_eq!((x, y), (10.5 + 2.0 * CARD_W, 16.5));
        // neighbouring slots touch exactly: no gap, no overlap
        let (x1, _) = slot_pos(0, l);
        let (x2, _) = slot_pos(1, l);
        assert_eq!(x1 + CARD_W, x2);
        let (_, y1) = slot_pos(0, l);
        let (_, y3) = slot_pos(3, l);
        assert_eq!(y1 - CARD_H, y3);
        // every slot fully inside the page
        for slot in 0..9 {
            let (x, y) = slot_pos(slot, l);
            assert!(x >= 0.0 && x + CARD_W <= 210.0 && y >= 0.0 && y + CARD_H <= 297.0);
        }
    }

    #[test]
    fn landscape_holds_two_rows_of_four() {
        let l = SheetLayout::Landscape2x4;
        assert_eq!(l.slots(), 8);
        // margins: (297 - 252)/2 = 22.5 horizontal, (210 - 176)/2 = 17 vertical
        assert_eq!(slot_pos(0, l).0, 22.5);
        let (_x, y) = slot_pos(0, l);
        assert_eq!(y, 210.0 - 17.0 - CARD_H);
        // four across the long side, two rows down
        let (x3, _) = slot_pos(3, l);
        assert_eq!(x3, 22.5 + 3.0 * CARD_W);
        let (_, y4) = slot_pos(4, l);
        assert_eq!(y4, y - CARD_H);
        for slot in 0..8 {
            let (x, y) = slot_pos(slot, l);
            assert!(x >= 0.0 && x + CARD_W <= 297.0 && y >= 0.0 && y + CARD_H <= 210.0);
        }
    }

    #[test]
    fn batch_matching_picks_exact_printings() {
        let mut cards: Vec<serde_json::Value> = serde_json::from_str(
            r#"[
            {"name": "Counterspell", "set": "dsc", "collector_number": "114"},
            {"name": "Counterspell", "set": "dsc", "collector_number": "83"}
        ]"#,
        )
        .unwrap();
        let m = take_match(
            &("counterspell".into(), Some("dsc".into()), Some("83".into())),
            &mut cards,
        )
        .unwrap();
        assert_eq!(m["collector_number"], "83");
        // name-only matches the remaining one, case-insensitively
        let m = take_match(&("COUNTERSPELL".into(), None, None), &mut cards).unwrap();
        assert_eq!(m["collector_number"], "114");
        assert!(take_match(&("counterspell".into(), None, None), &mut cards).is_none());
        // set+coll schema still requires the name to match, so a bogus
        // collector number can't silently grab a different card
        let mut cards2: Vec<serde_json::Value> = serde_json::from_str(
            r#"[
            {"name": "Abrade", "set": "hou", "collector_number": "138"}
        ]"#,
        )
        .unwrap();
        assert!(
            take_match(
                &("whatever".into(), Some("hou".into()), Some("138".into())),
                &mut cards2,
            )
            .is_none()
        );
        let m = take_match(
            &("abrade".into(), Some("hou".into()), Some("138".into())),
            &mut cards2,
        )
        .unwrap();
        assert_eq!(m["name"], "Abrade");
    }

    #[test]
    fn printings_sort_newest_first() {
        let mk = |coll: &str, year: u32| PrintingInfo {
            set: "x".into(),
            set_name: "X".into(),
            coll: coll.into(),
            artist: String::new(),
            thumb: String::new(),
            preview: String::new(),
            year,
        };
        let mut v = vec![mk("10", 2019), mk("2", 2023), mk("1", 2023), mk("5", 0)];
        sort_printings(&mut v);
        let order: Vec<&str> = v.iter().map(|p| p.coll.as_str()).collect();
        assert_eq!(order, ["1", "2", "10", "5"]);
    }

    #[test]
    fn mpcfill_trim_crops_bleed_and_resizes() {
        // MPC proportions at 200 dpi: 546×743 (2.73031" × 3.71457").
        // 1/8" from the height = round((743 / 3.58957) / 8) = 26px, so the
        // crop is 494×691 and the half-height output is 346 tall.
        // A black 26px bleed border around a white interior must vanish.
        let mut img = image::RgbaImage::from_pixel(546, 743, image::Rgba([0, 0, 0, 255]));
        for y in 26..717 {
            for x in 26..520 {
                img.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let out = mpcfill_trim(&png).expect("trim failed");
        let decoded = image::load_from_memory(&out).expect("decode failed");
        assert_eq!(decoded.height(), 346);
        assert!((246..=248).contains(&decoded.width()), "{}", decoded.width());
        let rgba = decoded.to_rgba8();
        // rounded corners are transparent; edge and centre are opaque white
        assert_eq!(rgba.get_pixel(0, 0)[3], 0);
        assert_eq!(rgba.get_pixel(decoded.width() / 2, 2), &image::Rgba([255, 255, 255, 255]));
        assert_eq!(
            rgba.get_pixel(decoded.width() / 2, decoded.height() / 2),
            &image::Rgba([255, 255, 255, 255])
        );
    }

    #[test]
    fn parses_plain_and_moxfield_lines() {
        let l = parse_deck_line("1 Birds of Paradise").unwrap();
        assert_eq!(
            l,
            DeckLine {
                qty: Some(1),
                name: "Birds of Paradise".into(),
                set: None,
                coll: None
            }
        );

        let l = parse_deck_line("4 Counterspell").unwrap();
        assert_eq!(l.qty, Some(4));

        let l = parse_deck_line("1 Codie, Ravenous Codex (FRA) 168").unwrap();
        assert_eq!(
            l,
            DeckLine {
                qty: Some(1),
                name: "Codie, Ravenous Codex".into(),
                set: Some("fra".into()),
                coll: Some("168".into())
            }
        );

        let l = parse_deck_line("1 Blazing Firesinger / Seething Song (SOS) 109").unwrap();
        assert_eq!(l.name, "Blazing Firesinger // Seething Song");
        assert_eq!(l.set.as_deref(), Some("sos"));
        assert_eq!(l.coll.as_deref(), Some("109"));

        // promo colls with letters, foil decorations, dashed colls
        let l = parse_deck_line("1 Caretaker's Talent (PBLB) 6p").unwrap();
        assert_eq!(l.name, "Caretaker's Talent");
        assert_eq!(l.set.as_deref(), Some("pblb"));
        assert_eq!(l.coll.as_deref(), Some("6p"));

        let l = parse_deck_line("1 Impact Tremors (FDN) 717 *F*").unwrap();
        assert_eq!(l.name, "Impact Tremors");
        assert_eq!(l.coll.as_deref(), Some("717"));

        let l = parse_deck_line("1 Welcoming Vampire (PVOW) 46★ *F*").unwrap();
        assert_eq!(l.name, "Welcoming Vampire");
        assert_eq!(l.set.as_deref(), Some("pvow"));
        assert_eq!(l.coll.as_deref(), Some("46"));

        let l = parse_deck_line("1 To Arms! (PLST) GPT-20").unwrap();
        assert_eq!(l.name, "To Arms!");
        assert_eq!(l.coll.as_deref(), Some("GPT-20"));

        let l = parse_deck_line("Lightning Bolt").unwrap();
        assert_eq!(
            l,
            DeckLine {
                qty: None,
                name: "Lightning Bolt".into(),
                set: None,
                coll: None
            }
        );
    }

    #[test]
    fn skips_export_section_headers() {
        let lines = parse_deck_lines(
            "Deck\n1 Birds of Paradise\nSideboard\n1 Abrade\nCommander\n1 Codie, Ravenous Codex\nAbout",
        );
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].name, "Birds of Paradise");
        // possessive/card-name tokens are not headers
        assert!(parse_deck_line("1 Commander's Authority").is_some());
        assert!(parse_deck_line("Deck").is_none());
        assert!(parse_deck_line("Sideboard:").is_none());
        assert!(parse_deck_line("ABOUT").is_none());
    }

    #[test]
    fn rtf_strips_to_plain_text() {
        let rtf = "{\\rtf1\\ansi\\ansicpg1252\n{\\fonttbl\\f0\\fswiss Helvetica;}\n\n\\f0\\fs24 \\cf0 1 Birds of Paradise\\\n1 Codie, Ravenous Codex (FRA) 168\\\n}";
        let text = rtf_to_text(rtf);
        let lines: Vec<_> = text
            .lines()
            .filter(|l| !l.trim().is_empty() && l.contains(' '))
            .collect();
        assert!(
            lines.iter().any(|l| l.contains("1 Birds of Paradise")),
            "{text:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Codie, Ravenous Codex (FRA) 168")),
            "{text:?}"
        );
        assert!(!text.contains("fonttbl"));
    }
}

// ---------- PDF ----------

pub fn build_pdf(images: &[Vec<u8>], out: &Path, layout: SheetLayout) -> Result<(), String> {
    let (pw, ph) = layout.page();
    let (doc, page1, layer1) = PdfDocument::new("leylineprint", Mm(pw), Mm(ph), "Page 1");
    let mut layer = doc.get_page(page1).get_layer(layer1);
    let per = layout.slots();
    for (i, png) in images.iter().enumerate() {
        if i > 0 && i % per == 0 {
            let (p, l) = doc.add_page(Mm(pw), Mm(ph), &format!("Page {}", i / per + 1));
            layer = doc.get_page(p).get_layer(l);
        }
        let (x, y) = slot_pos(i % per, layout);
        let dyn_img = flatten_on_white(png);
        // stretch the image to exactly fill the slot so card edges touch
        let mm_per_px = 25.4 / 300.0;
        let scale_x = CARD_W / (dyn_img.width() as f32 * mm_per_px);
        let scale_y = CARD_H / (dyn_img.height() as f32 * mm_per_px);
        let img = Image::from_dynamic_image(&dyn_img);
        img.add_to_layer(
            layer.clone(),
            ImageTransform {
                translate_x: Some(Mm(x)),
                translate_y: Some(Mm(y)),
                dpi: Some(300.0),
                scale_x: Some(scale_x),
                scale_y: Some(scale_y),
                ..Default::default()
            },
        );
        // cut line
        layer.set_outline_color(Color::Rgb(Rgb::new(0.6, 0.6, 0.6, None)));
        layer.set_outline_thickness(0.2);
        layer.add_rect(
            Rect::new(Mm(x), Mm(y), Mm(x + CARD_W), Mm(y + CARD_H)).with_mode(PaintMode::Stroke),
        );
    }
    doc.save(&mut BufWriter::new(
        fs::File::create(out).map_err(|e| e.to_string())?,
    ))
    .map_err(|e| e.to_string())
}

// ---------- public deck links (Moxfield / Archidekt) ----------

/// Browser UA: both sites answer script clients differently than browsers.
const DECK_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120 Safari/537.36";

static DECK_HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(45)))
        .build()
        .into()
});

/// Turn a public Moxfield or Archidekt deck link into deck-list text
/// ("N Name" per line) ready for the regular import pipeline.
pub fn fetch_deck_list_text(url: &str) -> Result<String, String> {
    let (site, id) = deck_url_parts(url)?;
    match site.as_str() {
        "moxfield" => moxfield_deck_text(&id),
        "archidekt" => archidekt_deck_text(&id),
        "mtggoldfish" => mtggoldfish_deck_text(&id),
        _ => Err(format!("unsupported site: {site}")),
    }
}

fn deck_url_parts(url: &str) -> Result<(String, String), String> {
    let rest = url
        .trim()
        .split('#')
        .next()
        .unwrap_or_default()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.trim_start_matches("www.");
    let id = path
        .strip_prefix("decks/")
        .or_else(|| path.strip_prefix("archetype/"))
        .and_then(|p| p.split('/').next())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("no deck id in link: {url}"))?;
    let site = match host {
        "moxfield.com" => "moxfield",
        // archideck.com is a common misspelling of the real host
        "archidekt.com" | "archideck.com" => "archidekt",
        "mtggoldfish.com" => "mtggoldfish",
        _ => return Err(format!("unsupported site: {host}")),
    };
    Ok((site.into(), id.into()))
}

/// Moxfield's public API, fetched with browser headers (its CDN challenges
/// script clients otherwise). Boards hold entries with a full Scryfall card.
fn moxfield_deck_text(id: &str) -> Result<String, String> {
    let body = DECK_HTTP
        .get(&format!("https://api2.moxfield.com/v3/decks/all/{id}"))
        .header("User-Agent", DECK_UA)
        .header("Accept", "application/json")
        .header("Referer", "https://moxfield.com/")
        .call()
        .map_err(map_err)?
        .into_body()
        .read_to_string()
        .map_err(map_err)?;

    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| "Moxfield returned no JSON".to_string())?;
    let mut out = Vec::new();
    for board in ["mainboard", "sideboard", "commanders"] {
        let Some(cards) = value
            .pointer(&format!("/boards/{board}/cards"))
            .and_then(|c| c.as_object())
        else {
            continue;
        };
        for entry in cards.values() {
            let qty = entry.get("quantity").and_then(|q| q.as_u64()).unwrap_or(1);
            let name = entry
                .pointer("/card/name")
                .and_then(|n| n.as_str())
                .map(str::trim)
                .filter(|n| !n.is_empty());
            if let Some(name) = name {
                out.push(format!("{qty} {name}"));
            }
        }
    }
    if out.is_empty() {
        return Err("no cards in the Moxfield deck".into());
    }
    Ok(out.join("\n"))
}

/// MTGGoldfish archetype pages embed the whole list in a hidden
/// `deck_input[deck]` value: "3 Forest 4 Balustrade Spy … sideboard …".
fn mtggoldfish_deck_text(slug: &str) -> Result<String, String> {
    let body = DECK_HTTP
        .get(&format!("https://www.mtggoldfish.com/archetype/{slug}"))
        .header("User-Agent", DECK_UA)
        .call()
        .map_err(map_err)?
        .into_body()
        .read_to_string()
        .map_err(map_err)?;

    let marker = "name=\"deck_input[deck]\" id=\"deck_input_deck\" value=\"";
    let Some(start) = body.find(marker) else {
        return Err("no deck list found on the MTGGoldfish page".into());
    };
    let start = start + marker.len();
    let Some(end) = body[start..].find('"') else {
        return Err("no deck list found on the MTGGoldfish page".into());
    };
    let raw = body[start..start + end]
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");

    // tokens alternate "N Name Name …"; board keywords split sections
    let mut out = Vec::new();
    let mut cur: Option<(u32, String)> = None;
    for word in raw.split_whitespace() {
        if word == "sideboard" || word == "maybeboard" {
            continue;
        }
        if let Ok(qty) = word.parse::<u32>() {
            if let Some((q, name)) = cur.take() {
                out.push(format!("{q} {name}"));
            }
            cur = Some((qty, String::new()));
            continue;
        }
        if let Some((_, name)) = cur.as_mut() {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(word);
        }
    }
    if let Some((q, name)) = cur {
        out.push(format!("{q} {name}"));
    }
    if out.is_empty() {
        return Err("no cards found on the MTGGoldfish page".into());
    }
    Ok(out.join("\n"))
}

/// The deck JSON's `cards` omits the sideboard; `/cards/` carries every card
/// with its board name in `categories`, so maybeboard stays out of the list.
fn archidekt_deck_text(id: &str) -> Result<String, String> {
    let body = DECK_HTTP
        .get(&format!("https://archidekt.com/api/decks/{id}/cards/"))
        .header("User-Agent", DECK_UA)
        .call()
        .map_err(map_err)?
        .into_body()
        .read_to_string()
        .map_err(map_err)?;
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| "Archidekt returned no JSON".to_string())?;
    let cards = value.as_array().ok_or("Archidekt deck has no cards")?;
    let mut out = Vec::new();
    for card in cards {
        // removed rows keep an entry with a deletion stamp
        if card.get("deletedAt").map(|v| !v.is_null()).unwrap_or(false) {
            continue;
        }
        let maybe = card
            .get("categories")
            .and_then(|c| c.as_array())
            .map(|a| a.iter().any(|v| v.as_str() == Some("Maybeboard")))
            .unwrap_or(false);
        if maybe {
            continue;
        }
        let qty = card.get("quantity").and_then(|q| q.as_u64()).unwrap_or(1);
        let name = card
            .pointer("/card/displayName")
            .and_then(|n| n.as_str())
            .or_else(|| {
                card.pointer("/card/oracleCard")
                    .and_then(|o| o.get("name"))
                    .and_then(|n| n.as_str())
            })
            .or_else(|| card.pointer("/card/oracleCard").and_then(|o| o.as_str()))
            .or_else(|| card.pointer("/card/name").and_then(|n| n.as_str()))
            .map(str::trim)
            .filter(|n| !n.is_empty());
        if let Some(name) = name {
            out.push(format!("{qty} {name}"));
        }
    }
    if out.is_empty() {
        return Err("no cards in the Archidekt deck".into());
    }
    Ok(out.join("\n"))
}
