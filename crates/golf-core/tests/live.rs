//! Live updates: a document sent once, then small messages that set its
//! strings and attributes from a time on.

use golf_core::{check, parse, parse_updates, Live, Rational, Timeline, Update};

const TEMPLATE: &str = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25" xml:lang="en">
  <head>
    <canvas width="1920" height="1080"/>
    <strings xml:lang="en"><s key="status">First half</s><s key="home-score">0</s><s key="name"></s></strings>
    <strings xml:lang="fil"><s key="status">Unang hati</s></strings>
  </head>
  <body>
    <layer id="bug">
      <text id="home" key="home-score" x="100" y="100" fill="#fff"/>
      <text id="status" key="status" x="100" y="200" fill="#fff"/>
    </layer>
    <layer id="lower" begin="indefinite">
      <group id="inner" begin="1s">
        <text id="name" key="name" x="100" y="900" fill="#fff"/>
      </group>
      <animate attr="opacity" from="0" to="1" dur="10f"/>
      <animate id="lower-out" attr="opacity" to="0" begin="indefinite" dur="10f"/>
    </layer>
  </body>
</golf>"##;

fn live() -> Live {
    let doc = parse(TEMPLATE).unwrap();
    assert_eq!(check(&doc), vec![]);
    Live::new(doc)
}

fn one(source: &str) -> Update {
    let mut updates = parse_updates(source).unwrap();
    assert_eq!(updates.len(), 1);
    updates.remove(0)
}

fn update(body: &str) -> Update {
    one(&format!(
        r#"<update xmlns="urn:x-golf:0.1" {body}</update>"#
    ))
}

fn secs(n: i64) -> Rational {
    Rational::from_int(n)
}

fn text(live: &Live, time: i64, id: &str, lang: &str) -> String {
    let doc = live.document_at(secs(time));
    let e = doc.element(id).unwrap();
    doc.text_of(e, lang).unwrap_or_default().to_string()
}

#[test]
fn a_string_holds_from_its_time_on() {
    let mut live = live();
    live.push(update(r#"at="10s"><s key="home-score">1</s>"#), secs(0))
        .unwrap();
    live.push(update(r#"at="20s"><s key="home-score">2</s>"#), secs(0))
        .unwrap();
    assert_eq!(text(&live, 9, "home", "en"), "0");
    assert_eq!(text(&live, 10, "home", "en"), "1");
    assert_eq!(text(&live, 19, "home", "fil"), "1");
    assert_eq!(text(&live, 20, "home", "en"), "2");
    // What the document is at a time does not depend on the order the
    // updates came in.
    let mut other = self::live();
    other
        .push(update(r#"at="20s"><s key="home-score">2</s>"#), secs(0))
        .unwrap();
    other
        .push(update(r#"at="10s"><s key="home-score">1</s>"#), secs(0))
        .unwrap();
    assert_eq!(other.document_at(secs(15)), live.document_at(secs(15)));
    assert_eq!(other.document_at(secs(25)), live.document_at(secs(25)));
    assert_ne!(live.revision(secs(9)), live.revision(secs(10)));
    assert_eq!(live.revision(secs(10)), live.revision(secs(19)));
}

#[test]
fn a_string_is_for_one_language_or_for_all() {
    let mut live = live();
    live.push(
        update(r#"at="1s"><s key="status" xml:lang="fil">Ikalawang hati</s>"#),
        secs(0),
    )
    .unwrap();
    assert_eq!(text(&live, 1, "status", "en"), "First half");
    assert_eq!(text(&live, 1, "status", "fil"), "Ikalawang hati");
    live.push(update(r#"at="2s"><s key="status">2-1</s>"#), secs(0))
        .unwrap();
    assert_eq!(text(&live, 2, "status", "en"), "2-1");
    assert_eq!(text(&live, 2, "status", "fil"), "2-1");
    // A language the document has no table for gets the value too.
    assert_eq!(text(&live, 2, "status", "de"), "2-1");
    live.push(
        update(r#"at="3s"><s key="status" xml:lang="de">Halbzeit</s>"#),
        secs(0),
    )
    .unwrap();
    assert_eq!(text(&live, 3, "status", "de"), "Halbzeit");
    assert_eq!(text(&live, 3, "status", "en"), "2-1");
}

#[test]
fn an_update_without_a_time_holds_from_when_it_came() {
    let mut live = live();
    live.push(update(r#"><s key="home-score">3</s>"#), secs(42))
        .unwrap();
    assert_eq!(text(&live, 41, "home", "en"), "0");
    assert_eq!(text(&live, 42, "home", "en"), "3");
}

#[test]
fn now_brings_a_waiting_layer_on_and_takes_it_off() {
    let mut live = live();
    let visible = |live: &Live, time: i64, id: &str| {
        let doc = live.document_at(secs(time));
        let timeline = Timeline::build(&doc).unwrap();
        timeline
            .visible_at(secs(time))
            .iter()
            .any(|e| e.element.id() == Some(id))
    };
    assert!(!visible(&live, 100, "lower"));
    live.push(
        update(r#"at="30s"><s key="name">Ana Cruz</s><set ref="lower" attr="begin" value="now"/>"#),
        secs(0),
    )
    .unwrap();
    assert!(!visible(&live, 29, "lower"));
    assert!(visible(&live, 30, "lower"));
    assert!(!visible(&live, 30, "name"));
    assert!(visible(&live, 31, "name"));
    let doc = live.document_at(secs(30));
    assert_eq!(doc.element("lower").unwrap().attr("begin"), Some("30s"));

    // Off: the waiting animation starts now, and the layer ends when it has
    // run.
    live.push(
        update(
            r#"at="40s"><set ref="lower-out" attr="begin" value="now"/><set ref="lower" attr="end" value="now+10f"/>"#,
        ),
        secs(0),
    )
    .unwrap();
    let doc = live.document_at(secs(40));
    // The animation's `begin` counts from its layer's, at 30 s.
    let (_, out) = doc.animation("lower-out").unwrap();
    assert_eq!(out.attr("begin"), Some("10s"));
    assert_eq!(doc.element("lower").unwrap().attr("end"), Some("202/5s"));
    assert!(visible(&live, 40, "lower"));
    assert!(!visible(&live, 41, "lower"));

    // Inside a group that began a second after the layer, `now` counts from
    // the group.
    live.push(
        update(r#"at="35s"><set ref="name" attr="end" value="now"/>"#),
        secs(0),
    )
    .unwrap();
    let doc = live.document_at(secs(35));
    assert_eq!(doc.element("name").unwrap().attr("end"), Some("4s"));
}

#[test]
fn a_reset_puts_back_everything_it_does_not_set() {
    let mut live = live();
    live.push(
        update(r##"at="5s"><s key="home-score">1</s><set ref="home" attr="fill" value="#f00"/>"##),
        secs(0),
    )
    .unwrap();
    live.push(
        update(r#"at="8s" reset="true"><s key="status">Half time</s>"#),
        secs(0),
    )
    .unwrap();
    assert_eq!(text(&live, 7, "home", "en"), "1");
    assert_eq!(text(&live, 8, "home", "en"), "0");
    assert_eq!(text(&live, 8, "status", "en"), "Half time");
    let doc = live.document_at(secs(8));
    assert_eq!(doc.element("home").unwrap().attr("fill"), Some("#fff"));
}

#[test]
fn an_update_that_cannot_apply_is_refused_whole() {
    let mut live = live();
    let refused = |live: &mut Live, body: &str| {
        let before = live.document_at(secs(100));
        let error = live.push(update(body), secs(50)).unwrap_err();
        assert_eq!(live.document_at(secs(100)), before, "{body}");
        assert!(live.is_empty());
        format!("{}: {}", error.code, error.message)
    };
    let message = refused(
        &mut live,
        r#"><s key="home-score">9</s><set ref="nobody" attr="x" value="1"/>"#,
    );
    assert!(message.starts_with("ref:"), "{message}");
    let message = refused(&mut live, r#"><set ref="home" attr="id" value="away"/>"#);
    assert!(message.contains("cannot change an `id`"), "{message}");
    let message = refused(&mut live, r#"><set ref="home" attr="x" value="now"/>"#);
    assert!(message.starts_with("time:"), "{message}");
    // The document it leaves must still be valid, in its declared profile.
    let message = refused(
        &mut live,
        r#"><set ref="home" attr="blend" value="multiply"/>"#,
    );
    assert!(message.contains("leaves the document invalid"), "{message}");
    let message = refused(
        &mut live,
        r#"><set ref="lower" attr="begin" value="soon"/>"#,
    );
    assert!(message.contains("leaves the document invalid"), "{message}");
    let message = refused(&mut live, r#"at="noon"><s key="a">b</s>"#);
    assert!(message.starts_with("time:"), "{message}");
}

#[test]
fn an_update_cannot_bring_in_an_image() {
    let doc = parse(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector">
  <head><canvas width="1920" height="1080"/>
    <defs><image id="away" src="images/away.png" width="10" height="10" role="decoration"/></defs>
  </head>
  <body><layer><image id="crest" src="images/home.png" x="0" y="0" width="10" height="10" alt="Crest"/></layer></body>
</golf>"#,
    )
    .unwrap();
    assert_eq!(check(&doc), vec![]);
    let mut live = Live::new(doc);
    live.push(
        update(r#"><set ref="crest" attr="src" value="images/away.png"/>"#),
        secs(1),
    )
    .unwrap();
    let error = live
        .push(
            update(r#"><set ref="crest" attr="src" value="https://example.com/x.png"/>"#),
            secs(2),
        )
        .unwrap_err();
    assert_eq!(error.code, "live");
}

#[test]
fn updates_are_read_from_xml_and_json() {
    let xml = parse_updates(
        r#"<updates xmlns="urn:x-golf:0.1">
  <update at="00:00:10:00"><s key="home-score">1</s></update>
  <update at="20s" reset="true"><s key="status" xml:lang="fil">Tapos na</s><set ref="home" attr="color" value="red"/></update>
</updates>"#,
    )
    .unwrap();
    assert_eq!(xml.len(), 2);
    assert_eq!(xml[0].at.as_deref(), Some("00:00:10:00"));
    assert!(xml[1].reset);
    assert_eq!(xml[1].strings[0].lang.as_deref(), Some("fil"));
    // American spellings are read as in a document.
    assert_eq!(xml[1].sets[0].attr.as_deref(), Some("colour"));

    let json = one(
        r#"{ "element": "update", "namespace": "urn:x-golf:0.1", "attrs": { "at": "20s", "reset": "true" },
  "children": [
    { "element": "s", "attrs": { "key": "status", "xml:lang": "fil" }, "text": "Tapos na" },
    { "element": "set", "attrs": { "ref": "home", "attr": "color", "value": "red" } }
  ] }"#,
    );
    assert_eq!(
        json.strings,
        xml[1]
            .strings
            .iter()
            .cloned()
            .map(|mut s| {
                s.pos = json.strings[0].pos;
                s
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(json.sets[0].value, xml[1].sets[0].value);

    for bad in [
        r#"<golf xmlns="urn:x-golf:0.1"/>"#,
        r#"<update/>"#,
        r#"<update xmlns="urn:x-golf:0.1" when="1s"/>"#,
        r#"<update xmlns="urn:x-golf:0.1" reset="yes"/>"#,
        r#"<update xmlns="urn:x-golf:0.1"><s>1</s></update>"#,
        r#"<update xmlns="urn:x-golf:0.1"><set ref="a" attr="x"/></update>"#,
        r#"<update xmlns="urn:x-golf:0.1"><layer/></update>"#,
        r#"<updates xmlns="urn:x-golf:0.1"><s key="a">1</s></updates>"#,
    ] {
        assert!(parse_updates(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_variant_can_set_an_animation_by_its_id() {
    let doc = parse(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
  <head><canvas width="1920" height="1080"/>
    <variant aspect="9:16"><set ref="slide" attr="to" value="translate(0, 300)"/></variant>
  </head>
  <body><layer><text id="t" x="0" y="0">Hi<animate id="slide" attr="transform" from="translate(0, 0)" to="translate(300, 0)" dur="1s"/></text></layer></body>
</golf>"#,
    )
    .unwrap();
    assert_eq!(check(&doc), vec![]);
    let tall = doc.with_variant("9:16").unwrap();
    let (_, slide) = tall.animation("slide").unwrap();
    assert_eq!(slide.attr("to"), Some("translate(0, 300)"));
}
