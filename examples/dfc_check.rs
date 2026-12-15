fn main() {
    let card = leylineprint::resolve("Terra, Magical Adept", None, None).unwrap();
    let faces = leylineprint::card_faces(&card).unwrap();
    println!("faces: {}", faces.len());
    let mut images = vec![];
    for (id, uri) in &faces {
        let (bytes, _) = leylineprint::download(id, uri).unwrap();
        images.push(bytes);
    }
    leylineprint::build_pdf(
        &images,
        std::path::Path::new("/tmp/dfc.pdf"),
        leylineprint::SheetLayout::default(),
    )
    .unwrap();
    println!("pdf written with {} images", images.len());
}
