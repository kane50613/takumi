use std::{
  fs::File,
  io::Read,
  path::Path,
  sync::atomic::{AtomicUsize, Ordering},
};

use super::*;
use crate::{resources::unicode_range::UnicodeRange, style::FromCssStr};

fn read_font_asset(relative: &str) -> Vec<u8> {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
  let mut bytes = Vec::new();
  let mut file = File::open(&path)
    .unwrap_or_else(|error| panic!("failed to open test font {}: {error}", path.display()));
  file
    .read_to_end(&mut bytes)
    .unwrap_or_else(|error| panic!("failed to read test font {}: {error}", path.display()));
  bytes
}

/// The bytes `source` registers, and their id.
fn blob(source: FontSource<'_>) -> FontBlob {
  let (data, id) = source.into_sfnt_with_id().unwrap();

  FontBlob::new(data, id)
}

/// `source` as [`FontResource::into_resolved`] leaves it.
fn resolved(source: FontSource<'_>) -> FontSource<'_> {
  FontResource::new(source).into_resolved().unwrap().source
}

/// The families fallback walks before the system fonts.
fn order(fonts: &Fonts) -> Vec<String> {
  fonts
    .registry
    .faces
    .fallback_families()
    .map(|(name, _)| name.to_string())
    .collect()
}

fn regular() -> FontSelection {
  FontSelection::new(400.0, 100.0, 0.0)
}

#[test]
fn a_family_listed_again_resolves_once() {
  let (fonts, _) = with_system_geist("Geist");
  let families =
    ["Geist", "Missing", "geist", "GEIST"].map(|name| FontFamilyToken::Owned(name.to_owned()));

  assert_eq!(fonts.font_group(&families, &regular()).len(), 1);
}

/// The id of the data the first face `family` resolves to draws with.
fn matched_id(fonts: &Fonts, family: FontFamilyToken) -> Option<ContentKey> {
  let group = fonts.font_group(&[family], &regular());
  let face = group.first()?.first()?;

  Some(face.typeface()?.id)
}

/// Fonts whose one system font is the Latin Geist under `family`, and its data's id.
fn with_system_geist(family: &str) -> (Fonts, ContentKey) {
  let bytes = read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf");
  let (_, id) = FontSource::from(bytes.clone()).into_sfnt_with_id().unwrap();
  let fonts = Fonts::with_system_fonts([FontResource::new(bytes).override_info(FontOverride {
    family_name: Some(family.into()),
    ..Default::default()
  })])
  .unwrap();

  (fonts, id)
}

fn geist_bytes() -> Vec<u8> {
  read_font_asset("../assets/fonts/geist/Geist[wght].woff2")
}

fn geist_mono_bytes() -> Vec<u8> {
  read_font_asset("../assets/fonts/geist/GeistMono[wght].woff2")
}

fn register_named(fonts: &mut Fonts, bytes: Vec<u8>, family_name: &str) -> Vec<RegisteredFamily> {
  fonts
    .register(FontResource::new(bytes).override_info(FontOverride {
      family_name: Some(family_name.into()),
      ..Default::default()
    }))
    .unwrap()
}

#[test]
fn register_returns_family_with_at_least_one_face() {
  let mut fonts = Fonts::default();
  let families = register_named(&mut fonts, geist_bytes(), "Geist Test");

  assert_eq!(families.len(), 1);
  assert_eq!(families[0].name, "Geist Test");
  assert!(!families[0].faces.is_empty());
}

/// `bytes`, a single-face sfnt, with its `head` table's `unitsPerEm` set to `units_per_em`.
fn with_units_per_em(mut bytes: Vec<u8>, units_per_em: u16) -> Vec<u8> {
  let table_count = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
  let head = (0..table_count)
    .map(|table| 12 + table * 16)
    .find(|&record| &bytes[record..record + 4] == b"head")
    .map(|record| u32::from_be_bytes(bytes[record + 8..record + 12].try_into().unwrap()))
    .unwrap() as usize;

  bytes[head + 18..head + 20].copy_from_slice(&units_per_em.to_be_bytes());
  bytes
}

/// `unitsPerEm` values at and beyond both inclusive bounds of OTS's range, and whether each is valid.
const UNITS_PER_EM_CASES: [(u16, bool); 5] = [
  (1, false),
  (15, false),
  (16, true),
  (16384, true),
  (16385, false),
];

fn geist_ttf_bytes() -> Vec<u8> {
  read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf")
}

/// A face registers only with a `unitsPerEm` in OTS's inclusive range of 16 to 16384.
#[test]
fn a_font_with_units_per_em_out_of_range_registers_no_face() {
  for (units_per_em, valid) in UNITS_PER_EM_CASES {
    let mut fonts = Fonts::default();
    let families = register_named(
      &mut fonts,
      with_units_per_em(geist_ttf_bytes(), units_per_em),
      "Geist",
    );

    assert_eq!(!families.is_empty(), valid, "unitsPerEm {units_per_em}");
  }
}

/// An `@font-face` file with a `unitsPerEm` outside OTS's range fails to load, so its rule moves
/// on to the next source.
#[test]
#[cfg(feature = "font-face")]
fn a_font_file_with_units_per_em_out_of_range_fails_to_load() {
  for (units_per_em, valid) in UNITS_PER_EM_CASES {
    let mut fonts = Fonts::default();
    let loaded = fonts.load_font_file(
      "geist.ttf",
      FontSource::from(with_units_per_em(geist_ttf_bytes(), units_per_em)),
    );

    assert_eq!(loaded.is_ok(), valid, "unitsPerEm {units_per_em}");
  }
}

/// The same bytes under another family share one decoded face, so one set of shaping tables.
#[test]
fn a_font_registered_under_two_families_shares_its_face() {
  let mut fonts = Fonts::default();

  register_named(&mut fonts, geist_bytes(), "Geist A");
  register_named(&mut fonts, geist_bytes(), "Geist B");

  let faces: Vec<_> = fonts.registry.faces.faces().collect();

  assert_eq!(faces.len(), 2);
  assert!(Arc::ptr_eq(
    faces[0].typeface().unwrap(),
    faces[1].typeface().unwrap()
  ));
}

fn register_weighted(fonts: &mut Fonts, weight: f32) {
  fonts
    .register(
      FontResource::new(geist_bytes()).override_info(FontOverride {
        family_name: Some("Geist".into()),
        weight: Some(weight),
        ..Default::default()
      }),
    )
    .unwrap();
}

/// One file declared at two weights keeps a face for each, as `@font-face` rules sharing a `src` do.
#[test]
fn a_font_registered_at_two_weights_keeps_both_faces() {
  let mut fonts = Fonts::default();

  register_weighted(&mut fonts, 400.0);
  register_weighted(&mut fonts, 700.0);
  register_weighted(&mut fonts, 700.0);

  let weights: Vec<_> = fonts
    .registry
    .faces
    .faces()
    .map(|face| face.descriptors.weight)
    .collect();

  assert_eq!(weights, vec![Some((400.0, 400.0)), Some((700.0, 700.0))]);
}

/// The ids of the faces `family` registers, in order.
fn source_ids(fonts: &Fonts, family: &str) -> Vec<ContentKey> {
  fonts
    .registry
    .faces
    .faces()
    .filter(|face| &*face.family == family)
    .map(|face| face.typeface().unwrap().id)
    .collect()
}

/// `bytes` registered under `family`, returning their source.
fn register_source(fonts: &mut Fonts, bytes: Vec<u8>, family: &str) -> RegisteredSource {
  let resource = FontResource::new(bytes)
    .override_info(FontOverride {
      family_name: Some(family.into()),
      ..Default::default()
    })
    .into_resolved()
    .unwrap();
  let source = resource.registered_source().unwrap();

  fonts.register(resource).unwrap();

  source
}

/// The id of the font file `bytes` decode to.
fn id(bytes: Vec<u8>) -> ContentKey {
  FontResource::new(bytes)
    .into_resolved()
    .unwrap()
    .registered_source()
    .unwrap()
    .id()
}

/// `bytes` decoded as a font of `family` that no registry holds.
fn load(fonts: &mut Fonts, bytes: Vec<u8>, family: &str) -> LoadedFont {
  fonts
    .load(FontResource::new(bytes).override_info(FontOverride {
      family_name: Some(family.into()),
      ..Default::default()
    }))
    .unwrap()
}

#[test]
fn unregistering_a_source_keeps_the_family_s_other_faces() {
  let mut fonts = Fonts::default();
  let sans = register_source(&mut fonts, geist_bytes(), "Shared");
  let mono = register_source(&mut fonts, geist_mono_bytes(), "Shared");

  register_source(&mut fonts, geist_bytes(), "Other");

  let revision = fonts.registry.revision;

  assert!(fonts.unregister_source("shared", &sans));
  assert_ne!(fonts.registry.revision, revision);
  assert_eq!(source_ids(&fonts, "Shared"), [mono.id()]);
  assert_eq!(source_ids(&fonts, "Other"), [sans.id()]);
  assert!(!fonts.unregister_source("Shared", &sans));
  assert!(fonts.unregister_source("Shared", &mono));
  assert_eq!(order(&fonts), ["Other"]);
}

/// The same bytes listed into one family twice, once under a `unicode-range`.
#[test]
fn each_listed_source_of_one_file_keeps_its_own_faces() {
  let mut fonts = Fonts::default();
  let resource = FontResource::new(geist_bytes())
    .override_info(FontOverride {
      family_name: Some("Shared".into()),
      ..Default::default()
    })
    .unicode_range([UnicodeRange::new(0x20, 0x7e)].into_iter().collect())
    .into_resolved()
    .unwrap();
  let latin = resource.registered_source().unwrap();
  let latin_font = fonts.load(resource).unwrap();
  let mono = load(&mut fonts, geist_mono_bytes(), "Shared");
  let all = load(&mut fonts, geist_bytes(), "Shared");
  let mut listed = fonts.with_listed([&latin_font, &mono, &all]);

  assert_eq!(
    source_ids(&listed, "Shared"),
    [latin.id(), id(geist_mono_bytes()), latin.id()]
  );
  assert!(listed.unregister_source("Shared", &latin));
  assert_eq!(
    source_ids(&listed, "Shared"),
    [id(geist_mono_bytes()), latin.id()]
  );
}

/// One file loaded twice under two weights, neither registered.
#[test]
fn fonts_loaded_from_the_same_bytes_share_their_decoded_faces() {
  let mut fonts = Fonts::default();
  let regular = load(&mut fonts, geist_bytes(), "Shared");
  let bold = fonts
    .load(
      FontResource::new(geist_bytes()).override_info(FontOverride {
        family_name: Some("Shared".into()),
        weight: Some(700.0),
        ..Default::default()
      }),
    )
    .unwrap();
  let typeface = |font: &LoadedFont| Arc::clone(font.faces[0].typeface().unwrap());

  assert!(Arc::ptr_eq(&typeface(&regular), &typeface(&bold)));
}

#[test]
fn listed_fonts_follow_the_registered_ones_in_list_order() {
  let mut fonts = Fonts::default();

  register_source(&mut fonts, geist_bytes(), "Shared");

  let sans = load(&mut fonts, geist_bytes(), "Shared");
  let mono = load(&mut fonts, geist_mono_bytes(), "Shared");
  let (sans_id, mono_id) = (id(geist_bytes()), id(geist_mono_bytes()));

  assert_eq!(
    source_ids(&fonts.with_listed([&mono, &sans]), "Shared"),
    [mono_id, sans_id]
  );
  assert_eq!(
    source_ids(&fonts.with_listed([&mono, &sans, &mono]), "Shared"),
    [sans_id, mono_id]
  );
  assert_eq!(
    source_ids(&fonts, "Shared"),
    [sans_id],
    "the registry stays"
  );
}

#[test]
fn renders_listing_the_same_fonts_share_a_revision() {
  let mut fonts = Fonts::default();
  let sans = load(&mut fonts, geist_bytes(), "Shared");
  let mono = load(&mut fonts, geist_mono_bytes(), "Shared");
  let again = load(&mut fonts, geist_bytes(), "Shared");
  let revision =
    |listed: &[&LoadedFont]| fonts.with_listed(listed.iter().copied()).registry.revision;

  assert_eq!(revision(&[]), fonts.registry.revision);
  assert_eq!(revision(&[&sans, &mono]), revision(&[&again, &mono]));
  assert_ne!(revision(&[&sans, &mono]), revision(&[&mono, &sans]));
  assert_ne!(revision(&[&sans]), fonts.registry.revision);
}

/// A face registered again takes precedence over faces registered since.
#[test]
fn a_face_registered_again_takes_precedence_again() {
  let mut fonts = Fonts::default();

  for wght in [300.0, 700.0, 300.0] {
    fonts
      .register(
        FontResource::new(geist_bytes()).override_info(FontOverride {
          family_name: Some("Geist".into()),
          axes: vec![("wght".to_owned(), wght)],
          ..Default::default()
        }),
      )
      .unwrap();
  }

  let wghts: Vec<_> = fonts
    .registry
    .faces
    .faces()
    .map(|face| face.descriptors.variation_settings[0].value)
    .collect();

  assert_eq!(wghts, vec![700.0, 300.0]);
}

/// The same bytes under another family or range reuse what a face still holds.
#[test]
fn a_font_registered_again_reuses_what_it_resolved_to() {
  let latin = || -> UnicodeRangeSet { [UnicodeRange::new(0x00, 0xff)].into_iter().collect() };
  let named = |family: &str| {
    FontResource::new(geist_bytes())
      .unicode_range(latin())
      .override_info(FontOverride {
        family_name: Some(family.into()),
        ..Default::default()
      })
  };
  let mut fonts = Fonts::default();

  fonts.register(named("A").into_resolved().unwrap()).unwrap();

  let held = fonts
    .registry
    .faces
    .faces()
    .find_map(|face| face.typeface())
    .map(|typeface| (*typeface.data).as_ref().as_ptr())
    .unwrap();
  let again = fonts.resolved(&named("B")).unwrap();

  let unranged = fonts.resolved(&FontResource::new(geist_bytes())).unwrap();

  assert_eq!(again.source.as_ref().as_ptr(), held);
  assert_eq!(unranged.source.as_ref().as_ptr(), held);
  drop(unranged);

  fonts.register(again).unwrap();
  fonts.unregister_family("A");
  assert!(fonts.resolved(&named("C")).is_some());

  fonts.unregister_family("B");
  assert!(fonts.resolved(&named("C")).is_none());
}

/// Other bytes of the same length resolve on their own, compared directly or by digest.
#[test]
fn a_font_of_the_same_length_is_not_mistaken_for_another() {
  let altered = |mut bytes: Vec<u8>| {
    *bytes.last_mut().unwrap() ^= 1;
    bytes
  };
  let sfnt = || read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf");
  let mut fonts = Fonts::default();

  for bytes in [sfnt(), geist_bytes()] {
    fonts
      .register(FontResource::new(bytes).into_resolved().unwrap())
      .unwrap();
  }

  for bytes in [sfnt(), geist_bytes()] {
    assert!(fonts.resolved(&FontResource::new(bytes.clone())).is_some());
    assert!(fonts.resolved(&FontResource::new(altered(bytes))).is_none());
  }
}

/// Finding out that a font is another one of the same length leaves the held bytes unread.
#[test]
fn a_font_of_the_same_length_is_told_apart_by_its_key() {
  struct Counted(Vec<u8>, AtomicUsize);

  impl AsRef<[u8]> for Counted {
    fn as_ref(&self) -> &[u8] {
      self.1.fetch_add(1, Ordering::Relaxed);
      &self.0
    }
  }

  let sfnt = read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf");
  let mut other = sfnt.clone();
  let held = Arc::new(Counted(sfnt, AtomicUsize::new(0)));
  let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::clone(&held) as _;
  let mut fonts = Fonts::default();

  *other.last_mut().unwrap() ^= 1;
  fonts
    .register(
      FontResource::new(FontSource::from_shared(shared))
        .into_resolved()
        .unwrap(),
    )
    .unwrap();

  let reads = held.1.load(Ordering::Relaxed);

  assert!(fonts.resolved(&FontResource::new(other)).is_none());
  assert_eq!(held.1.load(Ordering::Relaxed), reads);
}

/// Cloudflare Workers refuse a secret outside a request, where a font is often registered.
#[test]
fn a_font_registered_before_the_secret_is_found_after_it() {
  for bytes in [
    read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf"),
    geist_bytes(),
  ] {
    let mut fonts = Fonts::default();

    fonts
      .register(FontResource::new(bytes.clone()).into_resolved().unwrap())
      .unwrap();

    let registry = Arc::make_mut(&mut fonts.registry);
    let held = &mut registry.resolved_sources.get_mut(&bytes.len()).unwrap()[0];

    held.source = ContentKey::without_secret(&bytes);

    let id = held.id;
    let found = fonts.resolved(&FontResource::new(bytes)).unwrap();

    assert!(found.source.key() == Some(id));
  }
}

/// One `unicode-range` subset declared at two weights keeps a face for each.
#[test]
fn a_ranged_subset_registered_at_two_weights_keeps_both_faces() {
  let mut fonts = Fonts::default();
  let latin: UnicodeRangeSet = [UnicodeRange::new(0x00, 0xff)].into_iter().collect();
  let sfnt = read_font_asset("../assets/fonts/geist/geist-latin-wght-300-800.ttf");
  let mut padded = sfnt.clone();

  padded.extend([1; 8]);

  for (bytes, weight) in [(sfnt, 400.0), (padded, 700.0)] {
    fonts
      .register(
        FontResource::new(bytes)
          .override_info(FontOverride {
            family_name: Some("Geist".into()),
            weight: Some(weight),
            ..Default::default()
          })
          .unicode_range(latin.clone()),
      )
      .unwrap();
  }

  let weights: Vec<_> = fonts
    .registry
    .faces
    .faces()
    .map(|face| face.descriptors.weight)
    .collect();

  assert_eq!(weights, vec![Some((400.0, 400.0)), Some((700.0, 700.0))]);
}

#[test]
fn shared_sfnt_bytes_reach_the_font_system_uncopied() {
  let sfnt = blob(FontSource::from(geist_bytes())).data().to_vec();
  let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(sfnt);
  let address = (*bytes).as_ref().as_ptr();
  let blob = blob(FontSource::from_shared(Arc::clone(&bytes)));

  assert_eq!(blob.data().as_ptr(), address);
}

#[test]
fn static_bytes_keep_one_blob_id_without_reading_them() {
  static TTF: &[u8] = &[0x00, 0x01, 0x00, 0x00];
  static OTF: &[u8] = b"OTTO";

  let id = |bytes| blob(FontSource::from_static(bytes)).id();

  // Same slice, same id, so a re-registered face keeps the glyphs it resolved.
  assert_eq!(id(TTF), id(TTF));
  assert_ne!(id(TTF), id(OTF));
  let public_id = |bytes| resolved(FontSource::from_static(bytes)).id().unwrap();
  assert_eq!(public_id(TTF), public_id(TTF));
  assert_ne!(public_id(TTF), public_id(OTF));
}

#[test]
fn static_sfnt_bytes_reach_the_font_system_uncopied() {
  let sfnt: &'static [u8] = blob(FontSource::from(geist_bytes())).data().to_vec().leak();
  let blob = blob(FontSource::from_static(sfnt));

  assert_eq!(blob.data().as_ptr(), sfnt.as_ptr());
}

#[test]
fn a_static_woff2_face_keeps_its_id_through_decompression() {
  let woff2: &'static [u8] = geist_bytes().leak();
  let registered = blob(FontSource::from_static(woff2));
  let resolved_first = blob(resolved(FontSource::from_static(woff2)));

  // The bytes the font system holds are the decompressed sfnt either way, so only
  // the id carried past decompression keeps the two from being separate faces.
  assert_ne!(registered.data().as_ptr(), woff2.as_ptr());
  assert_eq!(registered.id(), resolved_first.id());
}

#[test]
fn shared_woff2_bytes_still_decompress() {
  let mut fonts = Fonts::default();
  let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(geist_bytes());
  let families = fonts
    .register(
      FontResource::new(FontSource::from_shared(bytes)).override_info(FontOverride {
        family_name: Some("Shared Geist".into()),
        ..Default::default()
      }),
    )
    .unwrap();

  assert_eq!(families[0].name, "Shared Geist");
  assert!(!families[0].faces.is_empty());
}

/// Concatenates sfnt fonts into a ttc, rebasing each table directory's offsets.
fn build_ttc(fonts: &[Vec<u8>]) -> Vec<u8> {
  let header_len = 12 + 4 * fonts.len();
  let mut ttc = Vec::new();
  ttc.extend_from_slice(b"ttcf");
  ttc.extend_from_slice(&1u16.to_be_bytes());
  ttc.extend_from_slice(&0u16.to_be_bytes());
  ttc.extend_from_slice(&(fonts.len() as u32).to_be_bytes());

  let mut base = header_len as u32;
  for font in fonts {
    ttc.extend_from_slice(&base.to_be_bytes());
    base += font.len() as u32;
  }

  for font in fonts {
    let base = ttc.len() as u32;
    let mut font = font.clone();
    let table_count = u16::from_be_bytes([font[4], font[5]]) as usize;
    for entry in 0..table_count {
      let offset_at = 12 + entry * 16 + 8;
      let offset = u32::from_be_bytes(font[offset_at..offset_at + 4].try_into().unwrap());
      font[offset_at..offset_at + 4].copy_from_slice(&(offset + base).to_be_bytes());
    }
    ttc.extend_from_slice(&font);
  }

  ttc
}

#[test]
fn multi_family_file_registers_in_face_order() {
  let geist = blob(FontSource::from(geist_bytes())).data().to_vec();
  let mono = blob(FontSource::from(geist_mono_bytes())).data().to_vec();
  let ttc = build_ttc(&[geist, mono]);

  for _ in 0..32 {
    let mut fonts = Fonts::default();
    let names: Vec<String> = fonts
      .register(FontResource::new(ttc.clone()))
      .unwrap()
      .into_iter()
      .map(|family| family.name)
      .collect();

    assert_eq!(names, ["Geist", "Geist Mono"]);
    assert_eq!(order(&fonts), names);
  }
}

#[test]
fn registering_same_bytes_twice_is_idempotent_in_order() {
  let mut fonts = Fonts::default();
  let first = register_named(&mut fonts, geist_bytes(), "Geist Test");
  let second = register_named(&mut fonts, geist_bytes(), "Geist Test");

  assert_eq!(format!("{second:?}"), format!("{first:?}"));

  // Registration order dedups by name: registering the same family name twice does not
  // list it twice, so default fallback selection stays stable.
  assert_eq!(
    order(&fonts)
      .iter()
      .filter(|name| *name == "Geist Test")
      .count(),
    1
  );
}

#[test]
fn font_override_family_name_renames_family() {
  let mut fonts = Fonts::default();
  let families = register_named(&mut fonts, geist_bytes(), "Renamed Family");

  assert_eq!(families[0].name, "Renamed Family");
  assert!(order(&fonts).contains(&"Renamed Family".to_string()));
}

#[test]
fn ranged_subsets_join_one_family() {
  let mut fonts = Fonts::default();

  for (bytes, range) in [
    (geist_bytes(), UnicodeRange::new(0x41, 0x5A)),
    (geist_mono_bytes(), UnicodeRange::new(0x61, 0x7A)),
  ] {
    let families = fonts
      .register(
        FontResource::new(bytes)
          .override_info(FontOverride {
            family_name: Some("Logical".into()),
            ..Default::default()
          })
          .unicode_range(UnicodeRangeSet::from_iter([range])),
      )
      .unwrap();

    assert_eq!(families[0].name, "Logical");
  }

  assert_eq!(order(&fonts), vec!["Logical".to_string()]);
  assert_eq!(
    fonts
      .registry
      .faces
      .faces()
      .filter(|face| !face.range().is_entire_range())
      .count(),
    2
  );
}

#[test]
fn registration_order_defines_default_fallbacks() {
  let mut fonts = Fonts::default();
  register_named(&mut fonts, geist_bytes(), "B Family");
  register_named(&mut fonts, geist_mono_bytes(), "A Family");

  assert_eq!(
    order(&fonts),
    vec!["B Family".to_string(), "A Family".to_string()]
  );
}

#[test]
fn system_fonts_fall_back_after_registered_families() {
  let (mut fonts, system) = with_system_geist("Embedded");

  register_named(&mut fonts, geist_mono_bytes(), "User Font");

  // Installed first, but selected last: a system font never shadows caller fonts.
  assert_eq!(order(&fonts), vec!["User Font".to_string()]);

  let ids: Vec<ContentKey> = fonts
    .fallback_faces(&regular())
    .iter()
    .filter_map(|face| Some(face.typeface()?.id))
    .collect();

  assert_eq!(ids.len(), 2);
  assert_eq!(ids.last(), Some(&system));
}

#[test]
fn a_family_resolves_to_system_fonts_only_without_registered_faces() {
  let (mut fonts, system) = with_system_geist("Geist");
  let geist = || FontFamilyToken::Owned("Geist".into());

  assert_eq!(matched_id(&fonts, geist()), Some(system));

  register_named(&mut fonts, geist_bytes(), "Geist");

  let registered = matched_id(&fonts, geist());

  assert!(registered.is_some_and(|id| id != system));
  assert!(fonts.unregister_family("Geist"));
  assert_eq!(matched_id(&fonts, geist()), Some(system));
  assert!(!fonts.unregister_family("Geist"));
}

#[test]
fn a_generic_family_lists_no_system_family() {
  let (mut fonts, _) = with_system_geist("Geist");
  let sans_serif = || FontFamilyToken::Generic(GenericFamilyType::SansSerif);

  assert_eq!(matched_id(&fonts, sans_serif()), None);

  fonts
    .register(
      FontResource::new(geist_bytes())
        .override_info(FontOverride {
          family_name: Some("Geist".into()),
          ..Default::default()
        })
        .generic_family(GenericFamily::SANS_SERIF),
    )
    .unwrap();

  assert!(matched_id(&fonts, sans_serif()).is_some());
  assert!(fonts.unregister_family("Geist"));
  assert_eq!(matched_id(&fonts, sans_serif()), None);
}

#[test]
fn a_registered_face_joins_a_generic_family_later() {
  let mut fonts = Fonts::default();
  let monospace = || FontFamilyToken::Generic(GenericFamilyType::Monospace);

  fonts.register(FontResource::new(geist_bytes())).unwrap();
  assert_eq!(matched_id(&fonts, monospace()), None);

  fonts
    .register(FontResource::new(geist_bytes()).generic_family(GenericFamily::MONOSPACE))
    .unwrap();
  assert!(matched_id(&fonts, monospace()).is_some());
}

#[test]
fn a_resolved_subset_holds_the_whole_font() {
  let basic_latin = || -> UnicodeRangeSet { [UnicodeRange::new(0x20, 0x7e)].into_iter().collect() };
  let (expected, expected_id) = FontSource::from(geist_bytes()).into_sfnt_with_id().unwrap();
  let resolved = FontResource::new(geist_bytes())
    .unicode_range(basic_latin())
    .into_resolved()
    .unwrap();
  let again = resolved.into_resolved().unwrap();
  let (data, id) = again.source.into_sfnt_with_id().unwrap();

  assert_eq!(id, expected_id);
  assert_eq!((*data).as_ref(), (*expected).as_ref());
}

#[test]
fn same_bytes_produce_the_same_blob_id() {
  let first = blob(FontSource::from(geist_bytes()));
  // Decoded up front rather than on registration, so the id has to come from the
  // decoded sfnt and not from whatever the caller happened to hand over.
  let second = blob(resolved(FontSource::from(geist_bytes())));
  let other = blob(FontSource::from(geist_mono_bytes()));

  // The glyph caches key on this id, so a re-registered face has to keep the entries
  // it already resolved.
  assert_eq!(first.id(), second.id());
  assert_ne!(first.id(), other.id());
}

#[test]
fn unknown_family_in_fallbacks_does_not_panic() {
  let fonts = Fonts::default();
  let unknown = FontFamily::from_css_str("Never Registered").unwrap();

  // Must not panic: an unresolved name simply yields an empty fallback bucket.
  let _snapshot = fonts.snapshot_with_fallbacks(Some(&unknown));
}

#[test]
#[cfg(not(feature = "woff"))]
fn a_build_without_woff_names_the_format_it_cannot_read() {
  let mut fonts = Fonts::default();
  let error = fonts
    .register(FontResource::new(b"wOFF\0\0\0\0".to_vec()))
    .unwrap_err();

  assert_eq!(
    error.to_string(),
    "This build cannot read WOFF fonts. Convert the font to a format it reads, such as TTF"
  );
}
