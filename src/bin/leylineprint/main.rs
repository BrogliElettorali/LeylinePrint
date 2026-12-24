//! egui GUI for leylineprint: search Scryfall, pick set/version, build a printable PDF.

mod theme;
mod updater;
#[cfg(target_os = "macos")]
mod vibrancy;
mod views;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, TextureHandle};
use leylineprint::{
    MpcHit, SheetLayout, TokenHit, autocomplete, card_faces, download, mpcfill_download,
    mpcfill_search, parse_deck_lines, printings, printings_by_oracle, resolve_batch, token_search,
};
use serde_json::Value;

pub const SLOTS: usize = 9;
pub const CARD_W_MM: f32 = 63.0;
pub const CARD_H_MM: f32 = 88.0;
pub const PAGE_W_MM: f32 = 210.0;
pub const PAGE_H_MM: f32 = 297.0;

pub fn deck_key(name: &str, set: &Option<String>, coll: &Option<String>) -> String {
    format!(
        "{name}|{}|{}",
        set.as_deref().unwrap_or(""),
        coll.as_deref().unwrap_or("")
    )
}

/// Display label for an unfetched card in the import failures box,
/// e.g. "Counterspell (dsc #83)" or just "Counterspell".
pub fn failure_label(name: &str, set: &Option<String>, coll: &Option<String>) -> String {
    match (set, coll) {
        (Some(set), Some(coll)) => format!("{name} ({set} #{coll})"),
        (Some(set), None) => format!("{name} ({set})"),
        _ => name.to_string(),
    }
}

/// One card in the deck: the resolved Scryfall card plus its downloaded art.
pub struct CardEntry {
    pub name: String,
    pub qty: u32,
    pub set: Option<String>,
    pub coll: Option<String>,
    pub card: Option<Value>,
    /// Downloaded PNG bytes, kept for the preview and for PDF generation.
    pub img: Option<Vec<u8>>,
    /// Back face of double-faced cards, if any.
    pub img_back: Option<Vec<u8>>,
    /// Per copy whether the back face prints (len == qty).
    pub backs: Vec<bool>,
    /// Per copy whether the front face prints (len == qty).
    pub fronts: Vec<bool>,
}

impl CardEntry {
    pub fn key(&self) -> String {
        deck_key(&self.name, &self.set, &self.coll)
    }
}

/// One printing/version of the selected card.
pub struct Printing {
    pub set: String,
    pub set_name: String,
    pub coll: String,
    pub artist: String,
    pub thumb: String,
    pub preview: String,
    pub year: u32,
}

/// Card picked from search, awaiting version/qty choice.
pub struct Selected {
    pub name: String,
    pub loading: bool,
    pub printings: Vec<Printing>,
    pub pick_coll: Option<String>,
    pub qty: u32,
    /// Thumbnail textures keyed by collector number.
    pub thumbs: HashMap<String, TextureHandle>,
    /// Thumbs whose download finished but whose texture isn't loaded yet.
    pub thumb_bytes: HashMap<String, Vec<u8>>,
    /// Larger `normal`-resolution textures for the 0.5s hover preview.
    pub previews: HashMap<String, TextureHandle>,
    /// Large preview bytes awaiting texture upload.
    pub preview_bytes: HashMap<String, Vec<u8>>,
    /// Collector numbers currently downloading their `normal` preview.
    pub preview_inflight: HashSet<String>,
    /// Printing currently hovered in the list, for the big preview.
    pub hover: Option<String>,
}

/// What the user is hovering over for the delayed larger-image preview.
#[derive(Clone, PartialEq, Eq)]
pub enum HoverTarget {
    Printing(String), // collector number
    Mpc(String),      // MPC Fill identifier
    Sheet(String),    // slot cache key
}

/// (name, qty, set, coll) lines waiting to be resolved.
pub type Pending = Vec<(String, u32, Option<String>, Option<String>)>;

/// One image file dragged in from the OS (alternative art).
pub struct LooseArt {
    pub name: String,
    pub bytes: Vec<u8>,
    /// How many copies print on the sheet.
    pub qty: u32,
}

/// What fills one slot on the sheet, in placement order.
#[derive(Clone, Copy)]
pub enum SlotSrc {
    Card(usize, u8, usize), // (index into App::cards, face, copy)
    Loose(usize),           // index into App::loose
}

pub enum Job {
    CardHits {
        query: String,
        result: Result<Vec<String>, String>,
    },
    MpcPreview {
        identifier: String,
        result: Result<Vec<u8>, String>,
    },
    TokenHits {
        query: String,
        result: Result<Vec<TokenHit>, String>,
    },
    MpcHits {
        query: String,
        result: Result<Vec<MpcHit>, String>,
    },
    MpcThumb {
        identifier: String,
        result: Result<Vec<u8>, String>,
    },
    MpcArt {
        identifier: String,
        name: String,
        qty: u32,
        result: Result<Vec<u8>, String>,
    },
    Printings {
        name: String,
        result: Result<Vec<Printing>, String>,
    },
    Thumb {
        name: String,
        coll: String,
        result: Result<Vec<u8>, String>,
    },
    Preview {
        name: String,
        coll: String,
        result: Result<Vec<u8>, String>,
    },
    SyncCard {
        i: usize,
        result: Result<(Value, Vec<u8>, Option<Vec<u8>>), String>,
    },
    SyncTick,
    SyncError(String),
    SyncDone,
    CardOk {
        name: String,
    },
    Pdf(Result<PathBuf, String>),
    Update(updater::Msg),
}

pub struct App {
    pub cards: Vec<CardEntry>,
    pub log: Vec<(bool, String)>, // (ok, text)
    tx: Option<Sender<Job>>,
    rx: Option<Receiver<Job>>,
    pub out_path: Option<PathBuf>,
    pub busy: bool,
    // unified search
    pub query: String,
    fired: String,
    pub searching: bool,
    searching_cards: bool,
    searching_tokens: bool,
    last_search: Option<Instant>,
    pub card_hits: Vec<String>,
    pub token_hits: Vec<TokenHit>,
    // MPC Fill art search
    pub mpc_query: String,
    mpc_fired: String,
    pub mpc_searching: bool,
    pub mpc_hits: Vec<MpcHit>,
    /// Card whose artwork strip is open, as a `searchq` group key.
    pub mpc_group: Option<String>,
    /// Artwork picked in the strip, awaiting the Add to Deck row (identifier).
    pub mpc_pick: Option<String>,
    /// Copies to add of the picked MPC artwork.
    pub mpc_qty: u32,
    last_mpc_search: Option<Instant>,
    /// Result thumbnails keyed by identifier.
    pub mpc_thumbs: HashMap<String, TextureHandle>,
    mpc_thumb_bytes: HashMap<String, Vec<u8>>,
    mpc_thumb_inflight: HashSet<String>,
    /// Larger CDN previews for the hover card, keyed by identifier.
    pub mpc_previews: HashMap<String, TextureHandle>,
    mpc_preview_bytes: HashMap<String, Vec<u8>>,
    mpc_preview_inflight: HashSet<String>,
    /// Full artworks currently downloading into the deck.
    mpc_art_inflight: HashSet<String>,
    pub selected: Option<Selected>,
    pub pending: Pending,
    /// (done, total) cards processed by the running import, for the progress bar.
    pub import_progress: Option<(usize, usize)>,
    pub import_open: bool,
    pub import_text: String,
    pub import_link_url: String,
    /// Cards from the current import batch that could not be fetched,
    /// shown in the red box in the import window.
    pub import_failures: Vec<String>,
    /// A queue_lines batch is still resolving (SyncDone clears it).
    import_inflight: bool,
    /// Card art textures for the preview, keyed by card key.
    pub tex_cache: HashMap<String, TextureHandle>,
    /// Image files dragged in from the OS, each taking one slot after the deck-list cards.
    pub loose: Vec<LooseArt>,
    /// Sheet geometry chosen in the UI.
    pub layout: SheetLayout,
    /// Set while the discard button waits for a confirming second click.
    pub discard_armed: Option<Instant>,
    /// Which page the armed discard belongs to.
    pub discard_page_armed: Option<usize>,
    /// Preview zoom factor (1 = fit panel width).
    pub zoom: f32,
    /// Delayed 0.5s hover preview state.
    pub hover_target: Option<HoverTarget>,
    pub hover_since: Option<Instant>,
    pub hover_pos: egui::Pos2,
    pub hover_frame_target: Option<HoverTarget>,
    pub hover_frame_meta: Option<(String, String)>,
    /// macOS vibrancy view installed on the first frame.
    vibrancy_done: bool,
    /// Self-update state, driven by the view bar's Check updates button.
    pub update: updater::State,
}

impl Default for App {
    fn default() -> Self {
        Self {
            cards: Vec::new(),
            log: Vec::new(),
            tx: None,
            rx: None,
            out_path: None,
            busy: false,
            query: String::new(),
            fired: String::new(),
            searching: false,
            searching_cards: false,
            searching_tokens: false,
            last_search: None,
            card_hits: Vec::new(),
            token_hits: Vec::new(),
            mpc_query: String::new(),
            mpc_fired: String::new(),
            mpc_searching: false,
            mpc_hits: Vec::new(),
            mpc_group: None,
            mpc_pick: None,
            mpc_qty: 1,
            last_mpc_search: None,
            mpc_thumbs: HashMap::new(),
            mpc_thumb_bytes: HashMap::new(),
            mpc_thumb_inflight: HashSet::new(),
            mpc_previews: HashMap::new(),
            mpc_preview_bytes: HashMap::new(),
            mpc_preview_inflight: HashSet::new(),
            mpc_art_inflight: HashSet::new(),
            selected: None,
            pending: Vec::new(),
            import_progress: None,
            import_open: false,
            import_text: String::new(),
            import_link_url: String::new(),
            import_failures: Vec::new(),
            import_inflight: false,
            tex_cache: HashMap::new(),
            loose: Vec::new(),
            layout: SheetLayout::default(),
            discard_armed: None,
            discard_page_armed: None,
            zoom: 1.0,
            hover_target: None,
            hover_since: None,
            hover_pos: egui::Pos2::ZERO,
            hover_frame_target: None,
            hover_frame_meta: None,
            vibrancy_done: false,
            update: updater::State::Idle,
        }
    }
}

impl App {
    fn worker_tx(&mut self) -> Sender<Job> {
        if self.tx.is_none() {
            let (tx, rx) = channel();
            self.tx = Some(tx.clone());
            self.rx = Some(rx);
        }
        self.tx.clone().unwrap()
    }

    /// Kick off a release check (no-op while one is running or an update is
    /// being installed).
    pub fn check_for_update(&mut self) {
        if matches!(
            self.update,
            updater::State::Checking | updater::State::Downloading { .. }
        ) {
            return;
        }
        self.update = updater::State::Checking;
        let tx = self.worker_tx();
        thread::spawn(move || {
            let _ = tx.send(Job::Update(updater::Msg::Check(updater::check())));
        });
    }

    /// Download and install the offered update; the app exits on success.
    pub fn start_update(&mut self) {
        let found = match &self.update {
            updater::State::Available { found } => found.clone(),
            _ => return,
        };
        self.update = updater::State::Downloading {
            found: found.clone(),
            percent: 0.0,
        };
        let tx = self.worker_tx();
        thread::spawn(move || updater::download_install(found, tx));
    }

    fn handle_update(&mut self, msg: updater::Msg) {
        match msg {
            updater::Msg::Check(Ok(Some(found))) => {
                self.update = updater::State::Available { found };
            }
            updater::Msg::Check(Ok(None)) => self.update = updater::State::UpToDate,
            updater::Msg::Check(Err(e)) => self.update = updater::State::Failed(e),
            updater::Msg::Progress(p) => {
                if let updater::State::Available { found } = &self.update {
                    self.update = updater::State::Downloading {
                        found: found.clone(),
                        percent: p,
                    };
                }
            }
            // the platform installer already relaunched the fresh app
            updater::Msg::Done => std::process::exit(0),
            updater::Msg::Fail(e) => self.update = updater::State::Failed(e),
        }
    }

    /// Queue deck-list lines for resolution. The same card listed twice in one
    /// import (mainboard + sideboard, two lists pasted together) adds up.
    /// Returns how many cards were queued.
    pub fn queue_lines(
        &mut self,
        lines: Vec<(String, u32, Option<String>, Option<String>)>,
    ) -> u32 {
        let existing: Vec<String> = self.cards.iter().map(|c| c.key()).collect();
        let mut order: Vec<String> = Vec::new();
        let mut qtys: HashMap<String, u32> = HashMap::new();
        let mut names: HashMap<String, (String, Option<String>, Option<String>)> = HashMap::new();
        for (name, qty, set, coll) in lines {
            let key = deck_key(&name, &set, &coll);
            if existing.contains(&key) {
                continue;
            }
            if !qtys.contains_key(&key) {
                order.push(key.clone());
                names.insert(key.clone(), (name, set, coll));
            }
            *qtys.entry(key).or_insert(0) += qty.max(1);
        }
        let jobs: Pending = order
            .into_iter()
            .filter_map(|key| {
                let (name, set, coll) = names.remove(&key)?;
                Some((name, *qtys.get(&key)?, set, coll))
            })
            .collect();
        let total: u32 = jobs.iter().map(|(_, qty, _, _)| *qty).sum();
        if jobs.is_empty() {
            return 0;
        }
        self.import_failures.clear();
        self.import_inflight = true;
        self.pending = jobs;
        self.import_progress = Some((0, self.pending.len()));
        self.busy = true;
        let jobs = self.pending.clone();
        let tx = self.worker_tx();
        thread::spawn(move || {
            // phase 1: resolve the whole deck in batched requests
            let reqs: Vec<(String, Option<String>, Option<String>)> = jobs
                .iter()
                .map(|(name, _qty, set, coll)| (name.clone(), set.clone(), coll.clone()))
                .collect();
            let results = match resolve_batch(&reqs) {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Job::SyncError(e));
                    let _ = tx.send(Job::SyncDone);
                    return;
                }
            };
            // phase 2: download all face images in parallel (image host has no rate limit)
            let targets: Vec<(usize, usize, String, String)> = results
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    let card = r.as_ref().ok()?;
                    card_faces(card).ok().map(|faces| {
                        faces
                            .into_iter()
                            .enumerate()
                            .map(move |(f, (id, uri))| (i, f, id, uri))
                            .collect::<Vec<_>>()
                    })
                })
                .flatten()
                .collect();
            let images: std::sync::Mutex<HashMap<(usize, usize), Result<Vec<u8>, String>>> =
                std::sync::Mutex::new(HashMap::new());
            let images_ref = &images;
            for chunk in targets.chunks(16) {
                std::thread::scope(|s| {
                    for (i, f, id, uri) in chunk {
                        let tx_dl = tx.clone();
                        s.spawn(move || {
                            let r = download(id, uri).map(|(b, _)| b);
                            images_ref.lock().unwrap().insert((*i, *f), r);
                            let _ = tx_dl.send(Job::SyncTick);
                        });
                    }
                });
            }
            // phase 3: report per card, in order
            for (i, (_name, _qty, _set, _coll)) in jobs.iter().enumerate() {
                let result = match &results[i] {
                    Err(e) => {
                        let _ = tx.send(Job::SyncTick); // counted even though no image
                        Err(e.clone())
                    }
                    Ok(card) => {
                        let lock = images.lock().unwrap();
                        let front = lock.get(&(i, 0));
                        let back = lock.get(&(i, 1));
                        let ok = |r: Option<&Result<Vec<u8>, String>>| -> Option<Vec<u8>> {
                            r.and_then(|x| x.as_ref().ok()).cloned()
                        };
                        match (ok(front), ok(back)) {
                            (Some(front), back) => Ok((card.clone(), front, back)),
                            _ => Err("image download missing".to_string()),
                        }
                    }
                };
                if tx.send(Job::SyncCard { i, result }).is_err() {
                    break;
                }
            }
            let _ = tx.send(Job::SyncDone);
        });
        total
    }

    pub fn pick_card(&mut self, name: &str) {
        self.selected = Some(Selected {
            name: name.into(),
            loading: true,
            printings: Vec::new(),
            pick_coll: None,
            qty: 1,
            thumbs: HashMap::new(),
            thumb_bytes: HashMap::new(),
            previews: HashMap::new(),
            preview_bytes: HashMap::new(),
            preview_inflight: HashSet::new(),
            hover: None,
        });
        let tx = self.worker_tx();
        let name = name.to_string();
        thread::spawn(move || {
            let result = printings(&name).map(|v| {
                v.into_iter()
                    .map(|p| Printing {
                        set: p.set,
                        set_name: p.set_name,
                        coll: p.coll,
                        artist: p.artist,
                        thumb: p.thumb,
                        preview: p.preview,
                        year: p.year,
                    })
                    .collect::<Vec<_>>()
            });
            let _ = tx.send(Job::Printings {
                name: name.clone(),
                result,
            });
        });
    }

    /// Like pick_card, but for a token variant: fetches printings by oracle id
    /// so same-name tokens (3/3 vs 5/5 Elephant) keep their own sets.
    pub fn pick_token(&mut self, name: &str, oracle: &str) {
        self.selected = Some(Selected {
            name: name.into(),
            loading: true,
            printings: Vec::new(),
            pick_coll: None,
            qty: 1,
            thumbs: HashMap::new(),
            thumb_bytes: HashMap::new(),
            previews: HashMap::new(),
            preview_bytes: HashMap::new(),
            preview_inflight: HashSet::new(),
            hover: None,
        });
        let tx = self.worker_tx();
        let name = name.to_string();
        let oracle = oracle.to_string();
        thread::spawn(move || {
            let result = printings_by_oracle(&oracle).map(|v| {
                v.into_iter()
                    .map(|p| Printing {
                        set: p.set,
                        set_name: p.set_name,
                        coll: p.coll,
                        artist: p.artist,
                        thumb: p.thumb,
                        preview: p.preview,
                        year: p.year,
                    })
                    .collect::<Vec<_>>()
            });
            let _ = tx.send(Job::Printings {
                name: name.clone(),
                result,
            });
        });
    }

    /// Kick off thumbnail downloads for printings whose art isn't cached yet,
    /// using a shared work-stealing queue so slow downloads don't block fast ones.
    pub fn fetch_thumbs(&mut self) {
        let Some(sel) = self.selected.as_ref() else {
            return;
        };
        let name = sel.name.clone();
        // cache-file-safe form of the name; the job must carry the real one
        let cache_name = sel.name.replace(['/', ' '], "__");
        let todo: VecDeque<(String, String, String)> = sel
            .printings
            .iter()
            .filter(|p| {
                !p.thumb.is_empty()
                    && !sel.thumbs.contains_key(&p.coll)
                    && !sel.thumb_bytes.contains_key(&p.coll)
            })
            .map(|p| (p.set.clone(), p.coll.clone(), p.thumb.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        if std::env::var_os("LEYLINE_DEBUG").is_some() {
            eprintln!("fetch_thumbs: {} todo for {name}", todo.len());
        }
        let workers = todo.len().min(12);
        let queue = Arc::new(Mutex::new(todo));
        let tx = self.worker_tx();
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let tx = tx.clone();
            let name = name.clone();
            let cache_name = cache_name.clone();
            thread::spawn(move || {
                loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some((set, coll, url)) = next else {
                        break;
                    };
                    // cache key must include card, set, and size: collector numbers
                    // repeat across sets, and download() trusts the cache
                    let id = format!("thumb-sm-{cache_name}-{set}-{coll}");
                    let r = download(&id, &url).map(|(b, _)| b);
                    if tx
                        .send(Job::Thumb {
                            name: name.clone(),
                            coll,
                            result: r,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    }

    /// Download the normal-resolution preview image for a hovered printing on demand.
    pub fn fetch_preview(&mut self, coll: &str) {
        let Some(sel) = self.selected.as_mut() else {
            return;
        };
        if sel.previews.contains_key(coll)
            || sel.preview_bytes.contains_key(coll)
            || sel.preview_inflight.contains(coll)
        {
            return;
        }
        let Some(pr) = sel.printings.iter().find(|p| p.coll == coll) else {
            return;
        };
        if pr.preview.is_empty() {
            return;
        }
        sel.preview_inflight.insert(coll.to_string());
        let name = sel.name.clone();
        let cache_name = sel.name.replace(['/', ' '], "__");
        let set = pr.set.clone();
        let coll = coll.to_string();
        let url = pr.preview.clone();
        let tx = self.worker_tx();
        thread::spawn(move || {
            let id = format!("preview-{cache_name}-{set}-{coll}");
            let r = download(&id, &url).map(|(b, _)| b);
            let _ = tx.send(Job::Preview {
                name,
                coll,
                result: r,
            });
        });
    }

    /// Fire the debounced MPC Fill art search, mirroring the Scryfall box's
    /// guards; the two searches are alternatives, so firing clears the other.
    pub fn fire_mpc_search(&mut self) {
        let mpc_q = self.mpc_query.trim().to_string();
        if mpc_q.len() < 2 || mpc_q == self.mpc_fired || self.mpc_searching {
            return;
        }
        if !self
            .last_mpc_search
            .map_or(true, |t| t.elapsed() >= Duration::from_millis(150))
        {
            return;
        }
        self.mpc_fired = mpc_q.clone();
        self.last_mpc_search = Some(Instant::now());
        self.mpc_searching = true;
        self.mpc_group = None;
        self.mpc_pick = None;
        self.query.clear();
        self.fired.clear();
        self.card_hits.clear();
        self.token_hits.clear();
        self.searching_cards = false;
        self.searching_tokens = false;
        self.searching = false;
        let tx = self.worker_tx();
        thread::spawn(move || {
            let result = mpcfill_search(&mpc_q);
            let _ = tx.send(Job::MpcHits {
                query: mpc_q,
                result,
            });
        });
    }

    /// Add `qty` copies of an MPC Fill artwork to the deck as loose art.
    /// The original file is downloaded and cropped once (mpcfill_download
    /// caches it); the copies are duplicates of that single crop.
    pub fn add_mpc_art(&mut self, hit: &MpcHit, qty: u32) {
        if self.mpc_art_inflight.contains(&hit.identifier) {
            return;
        }
        self.mpc_art_inflight.insert(hit.identifier.clone());
        let hit = hit.clone();
        let qty = qty.max(1);
        let tx = self.worker_tx();
        thread::spawn(move || {
            let result = mpcfill_download(&hit);
            let _ = tx.send(Job::MpcArt {
                identifier: hit.identifier.clone(),
                name: hit.name.clone(),
                qty,
                result,
            });
        });
    }

    /// Kick off thumbnail downloads for MPC Fill results whose art isn't
    /// cached yet, work-stealing across workers like the printing thumbs.
    pub fn fetch_mpc_thumbs(&mut self) {
        let todo: VecDeque<(String, String)> = self
            .mpc_hits
            .iter()
            .filter(|h| {
                !self.mpc_thumbs.contains_key(&h.identifier)
                    && !self.mpc_thumb_bytes.contains_key(&h.identifier)
                    && !self.mpc_thumb_inflight.contains(&h.identifier)
            })
            .map(|h| (h.identifier.clone(), h.thumb.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        let workers = todo.len().min(12);
        let queue = Arc::new(Mutex::new(todo));
        let tx = self.worker_tx();
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let tx = tx.clone();
            thread::spawn(move || {
                loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some((identifier, url)) = next else {
                        break;
                    };
                    let id = format!("mpc-thumb-{identifier}");
                    let r = download(&id, &url).map(|(b, _)| b);
                    if tx
                        .send(Job::MpcThumb {
                            identifier: identifier.clone(),
                            result: r,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    }

    /// Download the large CDN preview for a hovered MPC Fill result on demand.
    pub fn fetch_mpc_preview(&mut self, identifier: &str) {
        if self.mpc_previews.contains_key(identifier)
            || self.mpc_preview_bytes.contains_key(identifier)
            || self.mpc_preview_inflight.contains(identifier)
        {
            return;
        }
        let Some(hit) = self.mpc_hits.iter().find(|h| h.identifier == identifier) else {
            return;
        };
        if hit.large.is_empty() {
            return;
        }
        self.mpc_preview_inflight.insert(identifier.to_string());
        let identifier = identifier.to_string();
        let url = hit.large.clone();
        let tx = self.worker_tx();
        thread::spawn(move || {
            let id = format!("mpc-large-{identifier}");
            let r = download(&id, &url).map(|(b, _)| b);
            let _ = tx.send(Job::MpcPreview {
                identifier,
                result: r,
            });
        });
    }

    /// Remove every copy of the cards shown on the given page from the deck.
    pub fn discard_page(&mut self, page: usize) {
        let first = page * SLOTS;
        let last = first + SLOTS;
        // how many copies of each entry (and loose files) sit on this page
        let mut del_cards: HashMap<usize, u32> = HashMap::new();
        let mut slot = 0;
        for (idx, entry) in self
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| c.card.is_some())
        {
            for k in 0..entry.qty as usize {
                let faces = (entry.fronts.get(k) == Some(&true)) as usize
                    + (entry.backs.get(k) == Some(&true)) as usize;
                let s = slot + k * faces;
                if s < last && s + faces > first {
                    *del_cards.entry(idx).or_default() += 1;
                }
                slot += faces;
            }
        }
        let mut del_loose: Vec<usize> = Vec::new();
        for i in 0..self.loose.len() {
            if slot + i >= first && slot + i < last {
                del_loose.push(i);
            }
        }
        if del_cards.is_empty() && del_loose.is_empty() {
            return;
        }
        self.apply_removals(&del_cards, &del_loose);
    }

    /// Drop the given loose files and the deleted copies of deck cards.
    pub fn apply_removals(&mut self, del_cards: &HashMap<usize, u32>, del_loose: &[usize]) {
        // drop the loose files highest index first, to keep indices valid
        for &i in del_loose.iter().rev() {
            self.loose.remove(i);
        }
        // remove cards with the highest index first, same reason
        let mut idxs: Vec<usize> = del_cards.keys().copied().collect();
        idxs.sort_unstable();
        for idx in idxs.into_iter().rev() {
            let Some(entry) = self.cards.get_mut(idx) else {
                continue;
            };
            let n = del_cards[&idx];
            entry.qty = entry.qty.saturating_sub(n);
            entry.backs.truncate(entry.qty as usize);
            entry.fronts.truncate(entry.qty as usize);
            if entry.qty == 0 {
                self.cards.remove(idx);
            }
        }
    }

    /// Remove the card or loose art at `src`. `all` removes every copy;
    /// otherwise one copy goes and the entry survives while it keeps one.
    pub fn remove_slot(&mut self, src: SlotSrc, all: bool) {
        match src {
            SlotSrc::Card(idx, face, copy) => {
                // drop just the clicked face; the copy survives while it keeps one
                if !all {
                    let emptied = {
                        let Some(e) = self.cards.get_mut(idx) else {
                            return;
                        };
                        if face == 0 {
                            if let Some(f) = e.fronts.get_mut(copy) {
                                *f = false;
                            }
                        } else if let Some(b) = e.backs.get_mut(copy) {
                            *b = false;
                        }
                        e.fronts.get(copy) != Some(&true) && e.backs.get(copy) != Some(&true)
                    };
                    if emptied {
                        // last face gone: drop the whole copy
                        let mut del: HashMap<usize, u32> = HashMap::new();
                        del.insert(idx, 1);
                        self.apply_removals(&del, &[]);
                    }
                    return;
                }
                let mut del_cards: HashMap<usize, u32> = HashMap::new();
                del_cards.insert(
                    idx,
                    if all {
                        self.cards.get(idx).map(|c| c.qty).unwrap_or(1)
                    } else {
                        1
                    },
                );
                self.apply_removals(&del_cards, &[]);
            }
            SlotSrc::Loose(i) => {
                if let Some(a) = self.loose.get_mut(i) {
                    a.qty = if all { 0 } else { a.qty.saturating_sub(1) };
                    if a.qty == 0 {
                        self.apply_removals(&HashMap::new(), &[i]);
                    }
                }
            }
        }
    }

    /// Read an .rtf/.txt deck list and queue its lines for resolution.
    pub fn import_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("deck list", &["rtf", "txt"])
            .pick_file()
        else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => self.apply_import(&text),
            Err(e) => self.log.push((false, format!("read failed: {e}"))),
        }
    }

    pub fn apply_import(&mut self, text: &str) {
        let lines = parse_deck_lines(text);
        if lines.is_empty() {
            self.log.push((false, "no cards found in list".into()));
            return;
        }
        let jobs: Pending = lines
            .iter()
            .map(|l| {
                (
                    l.name.clone(),
                    l.qty.unwrap_or(1).max(1),
                    l.set.clone(),
                    l.coll.clone(),
                )
            })
            .collect();
        let n = self.queue_lines(jobs);
        self.log.push((true, format!("imported {n} cards")));
    }

    pub fn start_generate(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("proxies.pdf")
            .save_file()
        else {
            return; // user cancelled the save dialog
        };
        let entries: Vec<(String, Vec<u8>, Option<Vec<u8>>, u32, Vec<bool>, Vec<bool>)> = self
            .cards
            .iter()
            .filter_map(|c| {
                c.img.as_ref().map(|img| {
                    (
                        c.name.clone(),
                        img.clone(),
                        c.img_back.clone(),
                        c.qty,
                        c.backs.clone(),
                        c.fronts.clone(),
                    )
                })
            })
            .collect();
        let loose: Vec<(Vec<u8>, u32)> =
            self.loose.iter().map(|a| (a.bytes.clone(), a.qty)).collect();
        if entries.is_empty() && loose.is_empty() {
            self.log
                .push((false, "add some cards or drop image files first".into()));
            return;
        }
        let tx = self.worker_tx();
        let layout = self.layout;
        self.busy = true;
        thread::spawn(move || {
            let mut images = Vec::new();
            for (name, front, back, qty, backs, fronts) in &entries {
                for k in 0..*qty as usize {
                    if fronts.get(k) == Some(&true) {
                        images.push(front.clone());
                    }
                    if backs.get(k) == Some(&true) {
                        if let Some(back) = back {
                            images.push(back.clone());
                        }
                    }
                }
                let _ = tx.send(Job::CardOk { name: name.clone() });
            }
            // one crop, duplicated per copy — as the sheet preview already does
            for (bytes, qty) in &loose {
                for _ in 0..*qty {
                    images.push(bytes.clone());
                }
            }
            if images.is_empty() {
                let _ = tx.send(Job::Pdf(Err("no card images".into())));
                return;
            }
            let _ = tx.send(Job::Pdf(
                leylineprint::build_pdf(&images, &path, layout).map(|_| path),
            ));
        });
    }
}

impl App {
    /// Drain finished worker jobs into app state.
    pub fn drain(&mut self) {
        let rx = self.rx.take();
        if let Some(rx) = &rx {
            while let Ok(job) = rx.try_recv() {
                match job {
                    Job::CardHits { query, result } => {
                        self.searching_cards = false;
                        self.searching = self.searching_cards || self.searching_tokens;
                        if query == self.query {
                            if let Err(e) = &result {
                                self.log.push((false, format!("search failed: {e}")));
                            }
                            self.card_hits = result.unwrap_or_default();
                        }
                    }
                    Job::TokenHits { query, result } => {
                        self.searching_tokens = false;
                        self.searching = self.searching_cards || self.searching_tokens;
                        if query == self.query {
                            self.token_hits = result.unwrap_or_default();
                        }
                    }
                    Job::MpcHits { query, result } => {
                        self.mpc_searching = false;
                        // a newer search (or a switch to the Scryfall box)
                        // supersedes this result
                        if query == self.mpc_query.trim() {
                            match result {
                                Ok(hits) => {
                                    self.mpc_hits = hits;
                                    self.fetch_mpc_thumbs();
                                }
                                Err(e) => {
                                    self.mpc_hits.clear();
                                    self.log
                                        .push((false, format!("MPC Fill search failed: {e}")));
                                }
                            }
                        }
                    }
                    Job::MpcThumb { identifier, result } => {
                        self.mpc_thumb_inflight.remove(&identifier);
                        if let Ok(bytes) = result {
                            self.mpc_thumb_bytes.insert(identifier, bytes);
                        }
                    }
                    Job::MpcPreview { identifier, result } => {
                        self.mpc_preview_inflight.remove(&identifier);
                        if let Ok(bytes) = result {
                            self.mpc_preview_bytes.insert(identifier, bytes);
                        }
                    }
                    Job::MpcArt {
                        identifier,
                        name,
                        qty,
                        result,
                    } => {
                        self.mpc_art_inflight.remove(&identifier);
                        if self.mpc_pick.as_deref() == Some(identifier.as_str()) {
                            self.mpc_pick = None;
                        }
                        match result {
                            Ok(bytes) => {
                                self.log.push((true, format!("✓ {name} (MPC Fill)")));
                                self.loose.push(LooseArt {
                                    name,
                                    bytes,
                                    qty,
                                });
                            }
                            Err(e) => self.log.push((false, format!("✗ {name}: {e}"))),
                        }
                    }
                    Job::Printings { name, result } => {
                        let Some(sel) = self.selected.as_mut().filter(|s| s.name == name) else {
                            continue;
                        };
                        sel.loading = false;
                        match result {
                            Ok(ps) => {
                                // preselect the first printing
                                sel.pick_coll = ps.first().map(|p| p.coll.clone());
                                sel.printings = ps;
                            }
                            Err(e) => {
                                self.log.push((false, format!("✗ {name}: {e}")));
                                self.selected = None;
                            }
                        }
                        self.fetch_thumbs();
                    }
                    Job::Thumb { name, coll, result } => {
                        if std::env::var_os("LEYLINE_DEBUG").is_some() {
                            eprintln!("thumb job: name={name} coll={coll} ok={}", result.is_ok());
                        }
                        if let Ok(bytes) = result {
                            // drop results from a selection the user already left
                            if let Some(sel) = self.selected.as_mut().filter(|s| s.name == name) {
                                sel.thumb_bytes.insert(coll, bytes);
                            }
                        }
                    }
                    Job::Preview { name, coll, result } => {
                        if let Some(sel) = self.selected.as_mut().filter(|s| s.name == name) {
                            sel.preview_inflight.remove(&coll);
                            if let Ok(bytes) = result {
                                sel.preview_bytes.insert(coll, bytes);
                            }
                        }
                    }
                    Job::SyncCard { i, result } => {
                        let Some((name, qty, set, coll)) = self.pending.get(i).cloned() else {
                            continue;
                        };
                        match result {
                            Ok((card, bytes, back)) => {
                                let set_code = card["set"].as_str().unwrap_or("?").to_string();
                                let two_faces = back.is_some();
                                self.cards.push(CardEntry {
                                    name: name.clone(),
                                    qty,
                                    set,
                                    coll,
                                    card: Some(card),
                                    img: Some(bytes),
                                    img_back: back,
                                    backs: vec![two_faces; qty as usize],
                                    fronts: vec![true; qty as usize],
                                });
                                let faces = if two_faces { " + back" } else { "" };
                                self.log
                                    .push((true, format!("✓ {name} ({set_code}){faces}")));
                            }
                            Err(e) => {
                                self.log.push((false, format!("✗ {name}: {e}")));
                                self.import_failures.push(failure_label(
                                    &name, &set, &coll,
                                ));
                            }
                        }
                    }
                    Job::SyncDone => {
                        self.busy = false;
                        self.import_progress = None;
                        if self.import_inflight {
                            self.import_inflight = false;
                            // a clean import dismisses itself; failures stay
                            // open in the import window until the user closes it
                            if self.import_failures.is_empty() {
                                self.import_open = false;
                            }
                        }
                    }
                    Job::SyncTick => {
                        if let Some((done, total)) = &mut self.import_progress {
                            *done = (*done + 1).min(*total);
                        }
                    }
                    Job::SyncError(e) => {
                        self.log.push((false, format!("import failed: {e}")));
                        self.import_progress = None;
                    }
                    Job::CardOk { name } => self.log.push((true, format!("✓ {name}"))),
                    Job::Update(msg) => self.handle_update(msg),
                    Job::Pdf(result) => {
                        self.busy = false;
                        match result {
                            Ok(path) => {
                                self.log.push((true, format!("saved {}", path.display())));
                                self.out_path = Some(path);
                            }
                            Err(e) => self.log.push((false, format!("PDF failed: {e}"))),
                        }
                    }
                }
            }
        }
        self.rx = rx;
    }

    /// Decode downloaded thumbnail and hover-preview bytes into egui textures.
    pub fn load_thumbs(&mut self, ctx: &egui::Context) {
        // MPC Fill result thumbs decode regardless of any open selection
        let done_mpc: Vec<(String, Vec<u8>)> = std::mem::take(&mut self.mpc_thumb_bytes)
            .into_iter()
            .collect();
        for (identifier, bytes) in done_mpc {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                let tex = ctx.load_texture(
                    format!("mpc|{identifier}"),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                self.mpc_thumbs.insert(identifier, tex);
            }
        }
        let done_mpc_previews: Vec<(String, Vec<u8>)> = std::mem::take(&mut self.mpc_preview_bytes)
            .into_iter()
            .collect();
        for (identifier, bytes) in done_mpc_previews {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                let tex = ctx.load_texture(
                    format!("mpc-preview|{identifier}"),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                self.mpc_previews.insert(identifier, tex);
            }
        }
        let Some(sel) = self.selected.as_mut() else {
            return;
        };
        let done: Vec<(String, Vec<u8>)> =
            std::mem::take(&mut sel.thumb_bytes).into_iter().collect();
        for (coll, bytes) in done {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                let tex = ctx.load_texture(
                    format!("thumb|{}|{}", sel.name, coll),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                sel.thumbs.insert(coll, tex);
            }
        }
        let done_previews: Vec<(String, Vec<u8>)> =
            std::mem::take(&mut sel.preview_bytes).into_iter().collect();
        for (coll, bytes) in done_previews {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                let tex = ctx.load_texture(
                    format!("preview|{}|{}", sel.name, coll),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                sel.previews.insert(coll, tex);
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain();

        // install the frosted-glass backdrop once, behind the transparent layer
        #[cfg(target_os = "macos")]
        if !self.vibrancy_done {
            let frame = _frame;
            if let Some(w) = frame.winit_window() {
                vibrancy::install(w);
                self.vibrancy_done = true;
            }
        }

        // OS file drags: image files become loose art slots after the deck-list cards
        let dropped: Vec<_> = ui.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            views::add_dropped(self, dropped);
        }

        // fire a debounced parallel unified search while typing; the two boxes
        // are alternatives, so firing one clears the other's results
        if self.query.len() >= 2 && self.query != self.fired && !self.searching {
            if self
                .last_search
                .map_or(true, |t| t.elapsed() >= Duration::from_millis(150))
            {
                self.fired = self.query.clone();
                self.last_search = Some(Instant::now());
                self.searching_cards = true;
                self.searching_tokens = true;
                self.searching = true;
                self.mpc_query.clear();
                self.mpc_fired.clear();
                self.mpc_hits.clear();
                self.mpc_searching = false;
                let q1 = self.query.clone();
                let tx1 = self.worker_tx();
                thread::spawn(move || {
                    let result = autocomplete(&q1);
                    let _ = tx1.send(Job::CardHits { query: q1, result });
                });
                let q2 = self.query.clone();
                let tx2 = self.worker_tx();
                thread::spawn(move || {
                    let result = token_search(&q2);
                    let _ = tx2.send(Job::TokenHits { query: q2, result });
                });
            }
        }

        // fire the MPC Fill art search while typing in its box
        self.fire_mpc_search();

        // decode finished thumbnails into textures
        self.load_thumbs(ui.ctx());

        self.hover_frame_target = None;
        self.hover_frame_meta = None;

        // ----- full-bleed canvas: the sheet is the app -----
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                views::canvas(self, ui);
            });

        // floating Maps-style chrome over the canvas
        views::sidebar_area(self, ui.ctx());
        views::view_bar_area(self, ui.ctx());
        views::hover_preview(self, ui.ctx());

        if self.busy
            || self.searching
            || self.mpc_searching
            || self.discard_armed.is_some()
            || matches!(self.update, updater::State::Downloading { .. })
            || self.selected.as_ref().map_or(false, |s| s.loading)
        {
            ui.ctx().request_repaint();
        } else if self
            .selected
            .as_ref()
            .is_some_and(|s| s.thumbs.len() < s.printings.len() || !s.preview_inflight.is_empty())
            || self
                .mpc_hits
                .iter()
                .any(|h| !self.mpc_thumbs.contains_key(&h.identifier))
            || !self.mpc_preview_inflight.is_empty()
            || !self.mpc_preview_bytes.is_empty()
            || !self.mpc_art_inflight.is_empty()
        {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }

        // ----- import sheet -----
        views::import_window(self, ui.ctx());
    }
}

/// A tiny valid PNG, for feeding fake card art into the self-test.
fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::new(63, 88);
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

/// Headless render check: run the panels through egui at several widths so
/// layout panics (negative sizes etc.) show up without clicking around.
fn selftest() -> eframe::Result {
    use eframe::egui;
    for (idx, width) in [400.0_f32, 700.0, 1100.0].into_iter().enumerate() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        // alternate light/dark so both theme-toggle icons render headlessly
        ctx.set_theme(if idx % 2 == 0 {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        let mut app = App::default();
        app.selected = Some(Selected {
            name: "Counterspell".into(),
            loading: false,
            printings: (0..12)
                .map(|i| Printing {
                    set: format!("set{i}"),
                    set_name: format!("Set Number {i}"),
                    coll: format!("{}", i + 1),
                    artist: "Someone".into(),
                    thumb: String::new(),
                    preview: String::new(),
                    year: 2020 - i as u32,
                })
                .collect(),
            pick_coll: Some("3".into()),
            qty: 1,
            thumbs: Default::default(),
            thumb_bytes: Default::default(),
            previews: Default::default(),
            preview_bytes: Default::default(),
            preview_inflight: Default::default(),
            hover: None,
        });
        // fake resolved cards with art, so the preview actually places images
        app.cards.push(CardEntry {
            name: "Counterspell".into(),
            qty: 4,
            set: Some("dsc".into()),
            coll: Some("83".into()),
            card: Some(serde_json::json!({"set": "dsc"})),
            img: Some(tiny_png()),
            img_back: None,
            backs: vec![false; 4],
            fronts: vec![true; 4],
        });
        // give the selected printing a loaded thumbnail so the preview pane draws one
        let rgba = image::load_from_memory(&tiny_png()).unwrap().to_rgba8();
        let tex = ctx.load_texture(
            "thumb|Counterspell|3",
            egui::ColorImage::from_rgba_unmultiplied([63, 88], rgba.as_raw()),
            egui::TextureOptions::LINEAR,
        );
        app.selected
            .as_mut()
            .unwrap()
            .thumbs
            .insert("3".into(), tex);
        // fake MPC Fill results: one with a loaded thumb, one downloading,
        // one still placeholder, so every row state renders. Even widths show
        // the vertical name list, odd widths the open artwork strip.
        app.mpc_query = "island".into();
        app.mpc_hits = (0..3)
            .map(|i| MpcHit {
                name: format!("Island {i}"),
                source: "Test Source".into(),
                dpi: 800,
                identifier: format!("mpc-id-{i}"),
                searchq: "island".into(),
                thumb: String::new(),
                large: String::new(),
                full: String::new(),
            })
            .collect();
        app.mpc_art_inflight.insert("mpc-id-1".into());
        app.mpc_thumb_bytes.insert("mpc-id-0".into(), tiny_png());
        // one loose (MPC Fill) artwork row, so loose_row renders headlessly
        app.loose.push(LooseArt {
            name: "Counterspell".into(),
            bytes: tiny_png(),
            qty: 1,
        });
        app.mpc_group = (idx % 2 == 1).then(|| "island".to_string());
        app.load_thumbs(&ctx);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(width, 720.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| views::canvas(&mut app, ui));
                views::sidebar_area(&mut app, ui.ctx());
                views::view_bar_area(&mut app, ui.ctx());
                app.import_open = true;
                app.import_failures = vec![
                    "Counterspell (dsc #83)".to_string(),
                    "Not A Card".to_string(),
                ];
                views::import_window(&mut app, ui.ctx());
            },
        );
        out.textures_delta.clear();
    }
    println!("selftest ok");
    Ok(())
}

pub(crate) fn open_file(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let (prog, args): (&str, Vec<&str>) = ("open", vec![path.to_str().unwrap_or("")]);
    #[cfg(target_os = "windows")]
    let (prog, args): (&str, Vec<&str>) = ("cmd", vec!["/C", "start", ""]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let (prog, args): (&str, Vec<&str>) = ("xdg-open", vec![path.to_str().unwrap_or("")]);
    let _ = std::process::Command::new(prog).args(&args).spawn();
}

/// Dark gradient back — superellipse on macOS, plain circle elsewhere —
/// with the white leyline star from the reference symbol.
fn app_icon() -> eframe::egui::IconData {
    const N: f32 = 256.0;
    let mut rgba = vec![0u8; N as usize * N as usize * 4];
    fn set(rgba: &mut [u8], x: f32, y: f32, c: [u8; 4]) {
        if x >= 0.0 && y >= 0.0 && x < N && y < N {
            let i = ((y as usize) * N as usize + x as usize) * 4;
            rgba[i..i + 4].copy_from_slice(&c);
        }
    }
    // superellipse mask on macOS; Windows gets a plain circle back
    fn inside(x: f32, y: f32) -> bool {
        let c = N / 2.0;
        if !cfg!(target_os = "macos") {
            return (x - c).hypot(y - c) <= c - 4.0;
        }
        let a = (x - c).abs() / (c - 18.0);
        let b = (y - c).abs() / (c - 18.0);
        a.powi(5) + b.powi(5) <= 1.0
    }
    // royal-blue vertical gradient with a top-lit highlight
    for y in 0..N as u32 {
        for x in 0..N as u32 {
            let (fx, fy) = (x as f32, y as f32);
            if !inside(fx, fy) {
                continue;
            }
            let t = (fy / N).clamp(0.0, 1.0);
            // black gradient like the app chrome, lit from the top
            let mut c = [
                (34.0 - 11.0 * t) as u8,
                (34.0 - 11.0 * t) as u8,
                (38.0 - 12.0 * t) as u8,
            ];
            let h = (1.0 - fy / (N * 0.45)).max(0.0);
            if h > 0.0 {
                c[0] = (c[0] as f32 + 10.0 * h).min(255.0) as u8;
                c[1] = (c[1] as f32 + 10.0 * h).min(255.0) as u8;
                c[2] = (c[2] as f32 + 10.0 * h).min(255.0) as u8;
            }
            set(&mut rgba, fx, fy, [c[0], c[1], c[2], 255]);
        }
    }
    /// Alpha-composite `c` over whatever is already painted.
    fn blend(rgba: &mut [u8], x: f32, y: f32, c: [u8; 4]) {
        if x < 0.0 || y < 0.0 || x >= N || y >= N {
            return;
        }
        let i = ((y as usize) * N as usize + x as usize) * 4;
        let a = c[3] as f32 / 255.0;
        for ch in 0..4 {
            rgba[i + ch] = (c[ch] as f32 * a + rgba[i + ch] as f32 * (1.0 - a)).round() as u8;
        }
    }
    // the symbol as a white outline of the astroid star: black inside,
    // black behind; 3×3 supersampled so the concave edges stay clean
    const R_OUT: f32 = 100.0;
    const R_IN: f32 = 88.0;
    let (cx, cy) = (N / 2.0, N / 2.0);
    for y in 0..N as u32 {
        for x in 0..N as u32 {
            let mut hits = 0.0;
            for oy in [0.2_f32, 0.5, 0.8] {
                for ox in [0.2_f32, 0.5, 0.8] {
                    let dx = ((x as f32 + ox) - cx).abs();
                    let dy = ((y as f32 + oy) - cy).abs();
                    let d_out = (dx / R_OUT).powf(2.0 / 3.0) + (dy / R_OUT).powf(2.0 / 3.0);
                    let d_in = (dx / R_IN).powf(2.0 / 3.0) + (dy / R_IN).powf(2.0 / 3.0);
                    if d_out <= 1.0 && d_in > 1.0 {
                        hits += 1.0;
                    }
                }
            }
            if hits > 0.0 {
                blend(
                    &mut rgba,
                    x as f32,
                    y as f32,
                    [245, 245, 247, (hits / 9.0 * 255.0) as u8],
                );
            }
        }
    }
    // clip to the squircle
    for y in 0..N as u32 {
        for x in 0..N as u32 {
            if !inside(x as f32, y as f32) {
                let i = ((y as usize) * N as usize + x as usize) * 4;
                rgba[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    eframe::egui::IconData {
        rgba,
        width: N as u32,
        height: N as u32,
    }
}

/// Drive pick_token/pick_card → printings → thumbs → decode through real frames.
/// Usage: --pipe-test [name [oracle_id]]  (no oracle = card path)
fn pipe_test() -> eframe::Result {
    use eframe::egui;
    let args: Vec<String> = std::env::args().collect();
    let pos = args.iter().position(|a| a == "--pipe-test").unwrap();
    let name = args
        .get(pos + 1)
        .cloned()
        .unwrap_or_else(|| "Human Citizen".into());
    let oracle = args.get(pos + 2).cloned().filter(|s| !s.is_empty());
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    let mut app = App::default();
    match &oracle {
        Some(o) => app.pick_token(&name, o),
        None => app.pick_card(&name),
    }
    for frame in 0..200 {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.drain();
                app.load_thumbs(ui.ctx());
                egui::CentralPanel::default().show(ui, |ui| views::canvas(&mut app, ui));
                views::sidebar_area(&mut app, ui.ctx());
            },
        );
        out.textures_delta.clear();
        if frame % 40 == 0 {
            let s = app.selected.as_ref().unwrap();
            println!(
                "frame {frame}: loading={} printings={} pending_bytes={} thumbs={}",
                s.loading,
                s.printings.len(),
                s.thumb_bytes.len(),
                s.thumbs.len()
            );
        }
        if app
            .selected
            .as_ref()
            .map_or(false, |s| !s.thumbs.is_empty())
        {
            println!(
                "OK: thumbnail loaded for coll {:?}",
                app.selected
                    .as_ref()
                    .unwrap()
                    .thumbs
                    .keys()
                    .collect::<Vec<_>>()
            );
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    println!("FAIL: no thumbnail after 200 frames");
    Ok(())
}

/// Headless end-to-end check of the MPC Fill pipeline: fire a search, drain
/// hits and thumbnails, pick one artwork into the deck, then exercise the
/// delayed hover preview of the first result.
fn mpc_pipe_test() -> eframe::Result {
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    let mut app = App::default();
    app.mpc_query = "counterspell".into();
    app.fire_mpc_search();
    let mut picked = false;
    let mut hovering = false;
    for frame in 0..900 {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| {
                app.drain();
                app.load_thumbs(ui.ctx());
                views::sidebar_area(&mut app, ui.ctx());
                views::hover_preview(&mut app, ui.ctx());
            },
        );
        out.textures_delta.clear();
        if !picked && !app.mpc_searching && !app.mpc_hits.is_empty() {
            println!(
                "frame {frame}: {} hits, {} thumbs loaded",
                app.mpc_hits.len(),
                app.mpc_thumbs.len()
            );
            let hit = app.mpc_hits[0].clone();
            app.add_mpc_art(&hit, 3);
            picked = true;
        }
        if picked && app.loose.first().is_some_and(|a| a.qty == 3) && !hovering {
            println!(
                "OK: artwork in deck ({} loose, qty {}, {} thumbs, log: {:?})",
                app.loose.len(),
                app.loose[0].qty,
                app.mpc_thumbs.len(),
                app.log
            );
            if let Some(hit) = app.mpc_hits.first() {
                app.hover_frame_target = Some(HoverTarget::Mpc(hit.identifier.clone()));
                app.hover_frame_meta = Some((hit.name.clone(), format!("{} DPI", hit.dpi)));
            }
            hovering = true;
        }
        if hovering
            && app
                .mpc_hits
                .first()
                .is_some_and(|h| app.mpc_previews.contains_key(&h.identifier))
        {
            println!(
                "OK: hover preview loaded ({} previews cached)",
                app.mpc_previews.len()
            );
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    println!(
        "FAIL: pipeline incomplete (picked={picked}, hovering={hovering}, hits={}, loose={}, previews={})",
        app.mpc_hits.len(),
        app.loose.len(),
        app.mpc_previews.len()
    );
    std::process::exit(1);
}

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--pipe-test") {
        return pipe_test();
    }
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("--dump-icon") {
        let icon = app_icon();
        let img =
            image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba).expect("icon buffer");
        if let Some(path) = argv.get(2) {
            img.save(path).expect("write icon");
            println!("icon written to {path}");
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--mpc-pipe-test") {
        return mpc_pipe_test();
    }
    if std::env::args().any(|a| a == "--selftest") {
        return selftest();
    }
    if let Some(pos) = std::env::args().position(|a| a == "--save-icon") {
        if let Some(path) = std::env::args().nth(pos + 1) {
            let icon = app_icon();
            let img = image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba).unwrap();
            image::DynamicImage::ImageRgba8(img)
                .write_to(
                    &mut std::fs::File::create(&path).unwrap(),
                    image::ImageFormat::Png,
                )
                .unwrap();
            println!("icon saved to {path}");
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([860.0, 560.0])
            .with_icon(app_icon())
            // transparent so the NSVisualEffectView blur shows through
            .with_transparent(cfg!(target_os = "macos"))
            // Apple style: content runs under a transparent titlebar; the
            // vibrancy view frosts everything behind it, traffic lights float
            .with_fullsize_content_view(cfg!(target_os = "macos"))
            .with_titlebar_shown(!cfg!(target_os = "macos")),
        ..Default::default()
    };
    eframe::run_native(
        "Leyline Print",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::default()))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_label_includes_set_and_coll() {
        assert_eq!(
            failure_label("Counterspell", &Some("dsc".into()), &Some("83".into())),
            "Counterspell (dsc #83)"
        );
        assert_eq!(
            failure_label("Counterspell", &Some("dsc".into()), &None),
            "Counterspell (dsc)"
        );
        assert_eq!(failure_label("Counterspell", &None, &None), "Counterspell");
    }
}
