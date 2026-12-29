use std::{fs, path::Path, sync::LazyLock};

use takumi_core::{Fonts, resources::font::FontResource};

pub fn fonts() -> Fonts {
  FONTS.0.clone()
}

pub static FONTS: LazyLock<(Fonts, [String; 2])> = LazyLock::new(load_fonts);

pub fn load_fonts() -> (Fonts, [String; 2]) {
  let mut fonts = Fonts::default();
  let families = [
    "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
    "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
  ]
  .map(|path| {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");
    let registered = fonts
      .register(FontResource::new(data))
      .expect("load test font");

    registered.first().expect("registered family").name.clone()
  });

  (fonts, families)
}

pub(crate) fn fixture(name: &str) -> String {
  fs::read_to_string(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("fixtures")
      .join(name),
  )
  .expect("read html fixture")
}
