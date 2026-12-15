use std::{fs, path::PathBuf};

use clap::Parser;

#[derive(Parser)]
#[command(about = "Printable A4 proxy sheets for Magic cards, powered by Scryfall")]
struct Args {
    /// Card names to print
    names: Vec<String>,
    /// Text file with one card name per line
    #[arg(short, long)]
    file: Option<PathBuf>,
    /// Copies of each card
    #[arg(short = 'n', long, default_value_t = 1)]
    copies: u32,
    /// Prefer this set code (e.g. "spa"); default: latest printing
    #[arg(short, long)]
    set: Option<String>,
    /// Output PDF path
    #[arg(short, long, default_value = "proxies.pdf")]
    out: PathBuf,
}

fn main() {
    let args = Args::parse();

    let mut names: Vec<String> = args.names;
    if let Some(path) = &args.file {
        let text = fs::read_to_string(path).unwrap_or_else(|e| die(&format!("read {path:?}: {e}")));
        names.extend(
            text.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty()),
        );
    }
    // dedupe, keep order
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    if names.is_empty() {
        die("no cards given — pass names or --file");
    }

    let mut images: Vec<Vec<u8>> = Vec::new();
    for name in &names {
        print!("{name:>30} ... ");
        match leylineprint::fetch_card(name, args.set.as_deref(), None) {
            Ok((bytes, set)) => {
                println!("ok ({set})");
                for _ in 0..args.copies {
                    images.push(bytes.clone());
                }
            }
            Err(e) => println!("FAILED: {e}"),
        }
    }
    if images.is_empty() {
        die("nothing resolved, no PDF written");
    }

    leylineprint::build_pdf(&images, &args.out, leylineprint::SheetLayout::default())
        .unwrap_or_else(|e| die(&e));
    println!("\nwrote {} cards -> {}", images.len(), args.out.display());
}

fn die(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1);
}
