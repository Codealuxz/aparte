//! Fabrique les icônes de l'appli à partir du SVG : `cargo run --example icones -- <dossier de sortie>`.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

fn main() {
    let sortie = std::path::PathBuf::from(std::env::args().nth(1).expect("dossier de sortie attendu"));
    let arbre = Tree::from_str(include_str!("../ressources/icone.svg"), &Options::default(), &Resolvers::default()).unwrap();
    let rendre = |taille: u32| {
        let mut image = Pixmap::new(taille, taille).unwrap();
        let echelle = taille as f32 / arbre.size().width();
        resvg::render(&arbre, Transform::from_scale(echelle, echelle), &mut image.as_mut());
        image.encode_png().unwrap()
    };
    std::fs::write("ressources/icone.png", rendre(256)).unwrap();

    let jeu = sortie.join("aparte.iconset");
    std::fs::create_dir_all(&jeu).unwrap();
    for base in [16, 32, 128, 256, 512] {
        std::fs::write(jeu.join(format!("icon_{base}x{base}.png")), rendre(base)).unwrap();
        std::fs::write(jeu.join(format!("icon_{base}x{base}@2x.png")), rendre(base * 2)).unwrap();
    }
    let images: Vec<_> = [16, 32, 48, 256]
        .into_iter()
        .map(|t| image::codecs::ico::IcoFrame::with_encoded(rendre(t), t, t, image::ExtendedColorType::Rgba8).unwrap())
        .collect();
    let fichier = std::fs::File::create(sortie.join("aparte.ico")).unwrap();
    image::codecs::ico::IcoEncoder::new(fichier).encode_images(&images).unwrap();
}
