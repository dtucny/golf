use std::path::Path;

use golf_wasm::{Player, Prepare};

fn examples() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

/// Prepares the way a page does: fetch what is missing and try again.
fn prepare(player: &mut Player, lang: Option<&str>) -> Vec<String> {
    let mut fetched = Vec::new();
    loop {
        match player.prepare(640, 360, lang) {
            Ok(()) => return fetched,
            Err(Prepare::Missing(path)) => {
                assert!(!fetched.contains(&path), "{path} asked for twice");
                player.add_resource(&path, std::fs::read(examples().join(&path)).unwrap());
                fetched.push(path);
            }
            Err(Prepare::Failed(message)) => panic!("{message}"),
        }
    }
}

fn open() -> Player {
    let source = std::fs::read_to_string(examples().join("workshop-vlog.gol")).unwrap();
    let mut player = Player::new();
    player.open(&source).unwrap();
    player
}

#[test]
fn asks_for_resources_then_draws() {
    let mut player = open();
    let fetched = prepare(&mut player, None);
    assert!(fetched.iter().any(|p| p.ends_with(".woff2")), "{fetched:?}");

    assert!(player.render(8, 1).unwrap());
    assert_eq!(player.pixels().len(), 640 * 360 * 4);
    let [x0, y0, x1, y1] = player.dirty();
    assert!(x1 > x0 && y1 > y0, "the lower third is on screen at 8 s");
    assert!(x1 <= 640 && y1 <= 360);
    assert!(player.pixels().chunks(4).any(|p| p[3] == 255));

    // A moment later nothing has moved: the frame is reported unchanged,
    // and the pixels are still the ones a fresh draw gives.
    let before = player.pixels().to_vec();
    assert!(!player.render(801, 100).unwrap());
    assert_eq!(player.pixels(), before);
    let mut fresh = open();
    prepare(&mut fresh, None);
    fresh.render(801, 100).unwrap();
    assert_eq!(fresh.pixels(), before);

    // Before anything begins the frame is empty, with nothing left behind.
    assert!(player.render(0, 1).unwrap());
    assert_eq!(player.dirty(), [0; 4]);
    assert!(player.pixels().iter().all(|&b| b == 0));
}

/// Frames drawn one after another by one player, with everything it keeps
/// between them, are the frames a new player draws from nothing.
#[test]
fn kept_work_does_not_change_the_picture() {
    let mut player = open();
    prepare(&mut player, None);
    for n in 0..150 {
        // Every fifth of a second for thirty seconds, then back again.
        let tick = if n < 75 { n * 2 } else { (150 - n) * 2 - 1 };
        player.render(tick, 5).unwrap();
        if n % 9 == 0 {
            let mut fresh = open();
            prepare(&mut fresh, None);
            fresh.render(tick, 5).unwrap();
            let differing = player
                .pixels()
                .iter()
                .zip(fresh.pixels())
                .filter(|(a, b)| a.abs_diff(**b) > 1)
                .count();
            assert_eq!(differing, 0, "at {tick}/5 s");
            assert_eq!(player.dirty(), fresh.dirty(), "at {tick}/5 s");
        }
    }
}

#[test]
fn lists_languages_default_first() {
    let player = open();
    let languages = player.languages();
    assert_eq!(languages.first().map(String::as_str), Some("en"));
    assert!(languages.len() > 1, "{languages:?}");
    let unique: std::collections::BTreeSet<_> = languages.iter().collect();
    assert_eq!(unique.len(), languages.len());
}

#[test]
fn rejects_a_broken_document() {
    let mut player = Player::new();
    assert!(player.open("<golf").is_err());
    assert_eq!(
        player.prepare(640, 360, None),
        Err(Prepare::Failed("no document is open".into()))
    );
}

#[test]
fn c_interface_round_trip() {
    use golf_wasm::*;
    let source = std::fs::read(examples().join("workshop-vlog.gol")).unwrap();
    unsafe {
        let give = |bytes: &[u8]| {
            let ptr = golf_alloc(bytes.len());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            ptr
        };
        let said = |player: *const Player| {
            let bytes = std::slice::from_raw_parts(golf_text(player), golf_text_len(player));
            String::from_utf8(bytes.to_vec()).unwrap()
        };
        let player = golf_player_new();
        let ptr = give(&source);
        assert_eq!(golf_open(player, ptr, source.len()), 1);
        golf_free(ptr, source.len());
        golf_languages(player);
        assert!(said(player).starts_with("en\n"));

        loop {
            match golf_prepare(player, 320, 180, std::ptr::null(), 0) {
                1 => break,
                2 => {
                    let path = said(player);
                    let data = std::fs::read(examples().join(&path)).unwrap();
                    let (p, d) = (give(path.as_bytes()), give(&data));
                    assert_eq!(golf_add_resource(player, p, path.len(), d, data.len()), 1);
                    golf_free(p, path.len());
                    golf_free(d, data.len());
                }
                _ => panic!("{}", said(player)),
            }
        }
        assert_eq!(golf_render(player, 8.0 * 90000.0, 90000), 1);
        assert_eq!(golf_render(player, 8.01 * 90000.0, 90000), 2);
        assert_eq!(golf_pixels_len(player), 320 * 180 * 4);
        assert!(golf_dirty(player, 2) > golf_dirty(player, 0));
        assert_eq!(golf_render(player, 0.5, 1), 0);
        assert!(said(player).contains("whole number"));
        assert_eq!(golf_links(player, 8.0, 1), 1);
        assert_eq!(said(player), "[]");
        golf_hover(player, 0);
        golf_hover(player, -1);
        assert_eq!(golf_render(player, 8.0, 1), 2);
        assert_eq!(golf_links(player, 0.5, 1), 0);
        golf_player_free(player);
    }
}

const LINKS: &str = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector" frameRate="25" timeOffset="2s">
  <head><canvas width="640" height="360"/>
    <style id="hot" opacity="0.5"/></head>
  <body>
    <layer id="menu" begin="0s" dur="10s">
      <svg x="0" y="0" width="100" height="50" viewBox="0 0 100 50" alt="Say &quot;more&quot;"
        link="https://example.org/a?b=c" hoverStyle="hot"><rect width="100" height="50" fill="#FFFFFF"/></svg>
      <svg x="200" y="0" width="100" height="50" viewBox="0 0 100 50" alt="Part two" link="#part-2"
        hoverStyle="hot"><rect width="100" height="50" fill="#FFFFFF"/></svg>
      <svg x="400" y="0" width="100" height="50" viewBox="0 0 100 50" alt="Later" link="#t=20s">
        <rect width="100" height="50" fill="#FFFFFF"/></svg>
    </layer>
    <layer id="part-2" begin="12s" dur="5s">
      <svg x="0" y="0" width="100" height="50" viewBox="0 0 100 50" role="decoration">
        <rect width="100" height="50" fill="#FFFFFF"/></svg>
    </layer>
  </body>
</golf>"##;

#[test]
fn lists_links_and_draws_the_one_pointed_at() {
    use golf_core::Rational;
    use golf_wasm::Target;

    let mut player = Player::new();
    player.open(LINKS).unwrap();
    player.prepare(640, 360, None).unwrap();

    // The document's clock is two seconds ahead of the video's, so its 12 s
    // is the video's 10 s.
    let links = player.links(3, 1).unwrap();
    let targets: Vec<_> = links.iter().map(|l| l.target.clone()).collect();
    assert_eq!(
        targets,
        [
            Target::Address("https://example.org/a?b=c".into()),
            Target::Time(Rational::from_int(10)),
            Target::Time(Rational::from_int(18)),
        ]
    );
    assert_eq!(links[1].label.as_deref(), Some("Part two"));
    assert_eq!(links[1].corners[0], (200.0, 0.0));
    assert_eq!(links[1].corners[2], (300.0, 50.0));
    assert_eq!(
        golf_wasm::links_json(&links[..2]),
        r#"[{"label":"Say \"more\"","corners":[0,0,100,0,100,50,0,50],"address":"https://example.org/a?b=c"},{"label":"Part two","corners":[200,0,300,0,300,50,200,50],"time":10}]"#
    );

    let alpha = |player: &Player, x: usize| player.pixels()[(10 * 640 + x) * 4 + 3];
    assert!(player.render(3, 1).unwrap());
    assert_eq!((alpha(&player, 50), alpha(&player, 250)), (255, 255));

    // Pointing at a link is a new picture, though the time is the same.
    player.hover(Some(1));
    assert!(player.render(3, 1).unwrap());
    assert_eq!((alpha(&player, 50), alpha(&player, 250)), (255, 128));
    assert!(!player.render(3, 1).unwrap());
    player.hover(None);
    assert!(player.render(3, 1).unwrap());
    assert_eq!(alpha(&player, 250), 255);
    // A place that is not in the list is no link.
    player.hover(Some(7));
    assert!(!player.render(3, 1).unwrap());

    assert_eq!(player.links(16, 1).unwrap(), []);
}

#[test]
fn takes_live_updates_and_keeps_them_through_a_new_size() {
    let source = std::fs::read_to_string(examples().join("live-score.gol")).unwrap();
    let mut player = Player::new();
    player.open(&source).unwrap();
    prepare(&mut player, None);

    assert!(player.render(1, 1).unwrap());
    let before = player.pixels().to_vec();
    let [_, _, _, bottom] = player.dirty();
    assert!(bottom < 180, "only the score is on screen");

    // An update a page pushes while the frame at 2 s is on screen: the JSON
    // form, with no time of its own.
    let goal = r#"{ "element": "update", "namespace": "urn:x-golf:0.1", "children": [
        { "element": "s", "attrs": { "key": "home-score" }, "text": "1" },
        { "element": "s", "attrs": { "key": "lt-name" }, "text": "Ana Cruz" },
        { "element": "set", "attrs": { "ref": "lower", "attr": "begin", "value": "now" } } ] }"#;
    player.update(goal, 2, 1).unwrap();

    // Earlier frames are as they were; later ones have the lower third.
    assert!(!player.render(1, 1).unwrap());
    assert!(player.render(3, 1).unwrap());
    let [_, _, _, bottom] = player.dirty();
    assert!(bottom > 250, "the lower third is on screen");
    let after = player.pixels().to_vec();
    assert_ne!(after, before);

    // A refused update says why and changes nothing.
    let bad = r#"<update xmlns="urn:x-golf:0.1"><set ref="nobody" attr="x" value="1"/></update>"#;
    let error = player.update(bad, 3, 1).unwrap_err();
    assert!(error.contains("matches no element"), "{error}");
    assert!(!player.render(3, 1).unwrap());

    // A new scene, as a resize or a change of language makes, still has it.
    prepare(&mut player, None);
    assert!(player.render(3, 1).unwrap());
    assert_eq!(player.pixels(), after);
    prepare(&mut player, Some("fil"));
    assert!(player.render(3, 1).unwrap());
    assert_ne!(player.pixels(), after, "the period is in Filipino");

    // Opening a document forgets the updates for the last one.
    player.open(&source).unwrap();
    prepare(&mut player, None);
    player.render(3, 1).unwrap();
    let [_, _, _, bottom] = player.dirty();
    assert!(bottom < 180);
}
