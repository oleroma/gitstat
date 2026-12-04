
use super::*;

const GREEN: [u8; 3] = [46, 160, 67];
const BLUE: [u8; 3] = [0, 0, 255];

fn render_ico(svg: &[u8], tone: Tone) -> Result<Vec<u8>, Error> {
    Renderer::default().render("test", svg, tone)
}

fn draw(svg: &str, tone: Tone, size: u32) -> Vec<u8> {
    let all = render_all(svg.as_bytes(), tone.color(), &FOLDER_SIZES).unwrap();
    all.into_iter().find(|(s, _)| *s == size).unwrap().1
}

fn px(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * size + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

fn opaque_colors(rgba: &[u8]) -> std::collections::HashSet<[u8; 3]> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255)
        .map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// A blue square on the left, and on the right a square in
/// `currentColor` drawn the way `right` says.
fn halves(right: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16">
                <style>.cc {{ fill: currentColor }}</style>
                <rect width="16" height="16" fill="#0000ff"/>
                {right}
            </svg>"##
    )
}

#[test]
fn current_color_takes_the_tone_and_other_colours_stay() {
    let fill = r#"<rect x="16" width="16" height="16" fill="currentColor"/>"#;
    let stroke = r#"<rect x="20" y="4" width="8" height="8" fill="none"
                         stroke="currentColor" stroke-width="8"/>"#;
    let css_class = r#"<rect class="cc" x="16" width="16" height="16"/>"#;
    let css_style = r#"<rect style="fill: CurrentColor" x="16" width="16" height="16"/>"#;
    // The file's own `color`, however it is set, doesn't win.
    let own_color = r#"<g color="red" style="color: #123456 !important">
                             <rect x="16" width="16" height="16" fill="currentColor"/></g>"#;
    for (name, right) in [
        ("fill", fill),
        ("stroke", stroke),
        ("css class", css_class),
        ("css style", css_style),
        ("own color", own_color),
    ] {
        for tone in Tone::ALL {
            let rgba = draw(&halves(right), tone, 32);
            // 32 px across, 16 tall, centred: rows 8 to 23.
            assert_eq!(px(&rgba, 32, 4, 16), [0, 0, 255, 255], "{name} {tone:?}");
            let [r, g, b] = tone.color();
            assert_eq!(px(&rgba, 32, 24, 16), [r, g, b, 255], "{name} {tone:?}");
            assert_eq!(
                opaque_colors(&rgba),
                [BLUE, tone.color()].into(),
                "{name} {tone:?}"
            );
        }
    }
    // Stops, being paints too.
    let gradient = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">
            <linearGradient id="g"><stop offset="0" stop-color="currentColor"/>
            <stop offset="1" stop-color="currentColor"/></linearGradient>
            <rect width="8" height="8" fill="url(#g)"/></svg>"##;
    assert_eq!(
        opaque_colors(&draw(gradient, Tone::Synced, 16)),
        [GREEN].into()
    );
}

#[test]
fn no_current_color_is_a_tinted_silhouette() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
            <circle cx="8" cy="8" r="7" fill="#0000ff"/>
            <rect x="6" y="6" width="4" height="4" fill="#ffffff" opacity="0.5"/></svg>"##;
    for tone in Tone::ALL {
        for size in FOLDER_SIZES {
            let rgba = draw(svg, tone, size);
            let alphas: Vec<u8> = rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[..3] == tone.color()),
                "{tone:?} {size}: every pixel is the tone"
            );
            // The shape and its soft edge stay.
            assert_eq!(alphas[0], 0, "{size}: corner");
            let centre = ((size / 2) * size + size / 2) as usize;
            assert_eq!(alphas[centre], 255, "{size}: centre");
            assert!(alphas.iter().any(|&a| a > 0 && a < 255), "{size}: edges");
        }
    }
}

#[test]
fn keeps_aspect_and_centres() {
    // Wide: a full-bleed rect 2:1 fills the middle half of the rows.
    let wide = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
            <rect width="200" height="100" fill="currentColor"/></svg>"#;
    // Tall, sized by width and height without a viewBox.
    let tall = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="40">
            <rect width="10" height="40" fill="currentColor"/></svg>"#;
    for size in FOLDER_SIZES {
        let rgba = draw(wide, Tone::Local, size);
        let alpha = |x, y| px(&rgba, size, x, y)[3];
        let (top, bottom) = (size / 4, size * 3 / 4);
        for x in [0, size / 2, size - 1] {
            assert_eq!(alpha(x, top - 1), 0, "{size}: above at {x}");
            assert_eq!(alpha(x, top), 255, "{size}: top row at {x}");
            assert_eq!(alpha(x, bottom - 1), 255, "{size}: bottom row at {x}");
            assert_eq!(alpha(x, bottom), 0, "{size}: below at {x}");
        }
        // 1:4, so its edges may fall inside a pixel (7.5 to 12.5 at 20).
        let rgba = draw(tall, Tone::Local, size);
        let alpha = |x: f32, y| px(&rgba, size, x as u32, y)[3];
        let (left, right) = (size as f32 * 3.0 / 8.0, size as f32 * 5.0 / 8.0);
        assert_eq!(alpha(left.floor() - 1.0, size / 2), 0, "{size}: left of it");
        assert_eq!(alpha(left.ceil(), 0), 255, "{size}: its left column");
        assert_eq!(
            alpha(right.floor() - 1.0, size - 1),
            255,
            "{size}: its right column"
        );
        assert_eq!(alpha(right.ceil(), size / 2), 0, "{size}: right of it");
        let edge = alpha(left.floor(), size / 2);
        assert!(
            left.fract() == 0.0 || (edge > 0 && edge < 255),
            "{size}: soft edge"
        );
    }
}

#[test]
fn bad_svgs_are_errors_not_panics() {
    let big = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/>{}</svg>"#,
        " ".repeat(MAX_BYTES as usize)
    );
    let nested = |depth: usize| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">{}<rect width="1" height="1"/>{}</svg>"#,
            r#"<g opacity="0.9">"#.repeat(depth),
            "</g>".repeat(depth)
        )
    };
    let many = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg">{}</svg>"#,
        r#"<rect width="1" height="1"/>"#.repeat(MAX_NODES + 1)
    );
    // `<use>` chains nest in usvg without nesting in the XML: usvg
    // stops them at 1024 levels, on a stack that has room for that.
    let chain = |links: usize| {
        let mut defs = String::from(r#"<rect id="u0" width="1" height="1"/>"#);
        for i in 1..=links {
            defs += &format!(r##"<g id="u{i}"><use href="#u{}"/></g>"##, i - 1);
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><defs>{defs}</defs><use href="#u{links}"/></svg>"##
        )
    };
    // Within the limits, it draws.
    assert!(render_ico(nested(MAX_DEPTH - 2).as_bytes(), Tone::Synced).is_ok());
    for (name, svg) in [
        ("not xml", "hello".to_string()),
        ("not svg", "<html><body/></html>".to_string()),
        (
            "truncated",
            r#"<svg xmlns="http://www.w3.org/2000/svg"><rect"#.into(),
        ),
        (
            "empty",
            r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.into(),
        ),
        (
            "zero size",
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 0 0"><rect/></svg>"#.into(),
        ),
        ("too big", big),
        ("too deep", nested(MAX_DEPTH)),
        ("far too deep", nested(5000)),
        ("too many", many),
        ("long use chain", chain(1100)),
        (
            "entities",
            r#"<!DOCTYPE svg [<!ENTITY r "<rect width='1' height='1'/>">]>
                <svg xmlns="http://www.w3.org/2000/svg">&r;</svg>"#
                .into(),
        ),
        ("use chain", chain(MAX_DEPTH)),
    ] {
        let result = render_ico(svg.as_bytes(), Tone::Synced);
        assert!(result.is_err_and(|e| !e.transient), "{name}");
    }
    assert!(
        render_ico(&[0x1f, 0x8b, 0, 0], Tone::Synced).is_err(),
        "svgz"
    );
    assert!(
        render_ico(b"\xff\xfe<svg/>", Tone::Synced).is_err(),
        "UTF-16"
    );
}

#[test]
fn markup_depth_counts_what_the_parser_nests() {
    let depth = |text: &str| markup_depth(text).unwrap();
    assert_eq!(depth(""), 0);
    assert_eq!(depth("<svg/>"), 0);
    assert_eq!(depth("<svg><g><rect/></g><g/></svg>"), 2);
    assert_eq!(depth("<svg><g><g><g></g></g></g></svg>"), 4);
    // Markup that isn't elements.
    assert_eq!(
        depth("<?xml version='1.0'?><!-- <g><g> --><svg><![CDATA[<g><g>]]><g/></svg>"),
        1
    );
    // `>` and `/>` inside attribute values.
    assert_eq!(depth(r#"<svg a="x>y" b='/>'><g c="/"></g></svg>"#), 2);
    // A doctype line is fine, an internal subset isn't.
    let doctype = r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN"
            "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg><g/></svg>"#;
    assert_eq!(depth(doctype), 1);
    assert!(markup_depth("<!DOCTYPE svg [<!ENTITY a 'b'>]><svg/>").is_err());
    // Unclosed or stray tags only ever count high.
    assert_eq!(depth("<svg><g"), 2);
    assert_eq!(depth("</g></g><svg><g></g></svg>"), 2);

    // A doctype line still draws.
    let svg = format!(
            r#"<?xml version="1.0"?>{}"#,
            doctype.replace(
                "<svg><g/></svg>",
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1"/></svg>"#
            )
        );
    assert!(render_ico(svg.as_bytes(), Tone::Synced).is_ok());
}

#[test]
fn nothing_outside_the_file_is_loaded() {
    let dir = std::env::temp_dir().join(format!("gitstat-svg-href-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("other.svg");
    let square = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
            <rect width="8" height="8"/></svg>"#;
    std::fs::write(&other, square).unwrap();
    let data = format!(
        "data:image/svg+xml;utf8,{}",
        square
            .replace('<', "%3C")
            .replace('>', "%3E")
            .replace('"', "'")
    );
    for href in [
        other.to_string_lossy().into_owned(),
        "other.svg".into(),
        data,
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">
                    <image href="{href}" width="8" height="8"/></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &options(GREEN)).unwrap();
        assert!(!tree.root().has_children(), "{href}");
        assert!(render_ico(svg.as_bytes(), Tone::Synced).is_err(), "{href}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_readme_example_draws() {
    // Git for Windows checks README.md out with CRLF under core.autocrlf.
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
        .unwrap()
        .replace("\r\n", "\n");
    let start = readme.find("```svg\n").expect("an svg example") + 7;
    let svg = &readme[start..start + readme[start..].find("```").unwrap()];
    let rgba = draw(svg, Tone::Local, 48);
    // A disc in the tone with a white mark, on transparent corners.
    assert_eq!(px(&rgba, 48, 0, 0)[3], 0);
    let [r, g, b] = Tone::Local.color();
    assert_eq!(px(&rgba, 48, 24, 40), [r, g, b, 255]);
    assert!(opaque_colors(&rgba).contains(&[255, 255, 255]));
}

#[test]
fn render_ico_has_every_folder_size() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
            <path d="M2 12 L12 2 L22 12 L12 22 Z" fill="currentColor"/></svg>"#;
    let ico = render_ico(svg.as_bytes(), Tone::Attention).unwrap();
    assert_eq!(
        u16::from_le_bytes([ico[4], ico[5]]) as usize,
        FOLDER_SIZES.len()
    );
    let images: Vec<_> = FOLDER_SIZES
        .iter()
        .map(|&s| (s, draw(svg, Tone::Attention, s)))
        .collect();
    assert_eq!(ico, icon::encode_ico(&images));
    assert_eq!(ico, render_ico(svg.as_bytes(), Tone::Attention).unwrap());
}

#[test]
fn file_names_follow_repo_tone_and_svg() {
    let (a, b) = (Path::new("/dev/a"), Path::new("/dev/b"));
    let name = file_name(a, Tone::Local, b"<svg/>");
    assert!(
        name.starts_with("repo-") && name.contains("-amber-"),
        "{name}"
    );
    assert!(name.ends_with(".ico") && is_repo_icon_file(&name));
    assert_eq!(name, file_name(a, Tone::Local, b"<svg/>"), "stable");
    let others = [
        file_name(b, Tone::Local, b"<svg/>"),
        file_name(a, Tone::Synced, b"<svg/>"),
        file_name(a, Tone::Attention, b"<svg/>"),
        file_name(a, Tone::Local, b"<svg />"),
    ];
    let all: std::collections::HashSet<_> = others.iter().chain([&name]).collect();
    assert_eq!(all.len(), 5);
    // FNV-1a's published test vector: the hash never changes.
    assert_eq!(fnv(&[b"a"]), 0xaf63_dc4c_8601_ec8c);
    assert!(is_repo_icon_file("repo-1-green-2.ico.tmp"));
    assert!(!is_repo_icon_file("synced-v2.ico"));
    assert!(!is_repo_icon_file("repo-1-green-2.png"));
}

/// The review's fan-out: one path of `segments` segments, used through
/// `levels` levels of ten `<use>`s each.
fn fan_out(levels: usize, segments: usize) -> String {
    let mut d = String::from("M0 0");
    for i in 0..segments {
        d += &format!(" L{} {}", i % 30, (i * 7) % 30);
    }
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><path id="l0" d="{d}" fill="currentColor"/>"#
    );
    for level in 1..=levels {
        svg += &format!(r#"<g id="l{level}">"#);
        for _ in 0..10 {
            svg += &format!(r##"<use href="#l{}"/>"##, level - 1);
        }
        svg += "</g>";
    }
    svg + &format!(r##"</defs><use href="#l{levels}"/></svg>"##)
}

fn expansion(svg: &str) -> Result<(), String> {
    check_expansion(&roxmltree::Document::parse(svg).unwrap())
}

fn svg8(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">{body}</svg>"#)
}

#[test]
fn expansion_is_refused_before_usvg_builds_it() {
    let start = std::time::Instant::now();
    let rect = r#"<rect width="1" height="1"/>"#;
    let rects = |n: usize| rect.repeat(n);
    let pattern = format!(
        r#"<pattern id="p" width="1" height="1">{}</pattern>"#,
        rects(200)
    );
    let gradient = format!(
        r#"<linearGradient id="g">{}</linearGradient>"#,
        r#"<stop offset="0"/>"#.repeat(300)
    );
    let marker = format!(r#"<marker id="m">{}</marker>"#, rects(50));
    let many = |attrs: &str| format!(r#"<rect width="1" height="1" {attrs}/>"#).repeat(600);
    let cycle = |kind: &str, attr: &str, value: &str| {
        ["a", "b", "c"]
            .iter()
            .zip(["b", "c", "a"])
            .map(|(id, next)| {
                format!(
                    r#"<{kind} id="{id}"><rect width="1" height="1" {attr}="{}"/></{kind}>"#,
                    value.replace("ID", next)
                )
            })
            .collect::<String>()
            + &format!(
                r#"<rect width="8" height="8" {attr}="{}"/>"#,
                value.replace("ID", "a")
            )
    };
    for (name, svg, why) in [
            // 40 KiB that usvg takes seconds and a GiB to build.
            (
                "long path, used 10⁴ times",
                fan_out(4, 10_000),
                "too many shapes",
            ),
            ("10⁵ copies", fan_out(5, 0), "too many shapes"),
            // usvg follows the plain href wherever it sits; the checker
            // must not be shown a harmless xlink:href in front of it.
            (
                "href behind a harmless xlink:href",
                fan_out(5, 0).replace(
                    "<use href=",
                    r##"<use xlink:href="#none" href="##,
                ).replace(
                    r#"<svg xmlns="http://www.w3.org/2000/svg""#,
                    r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#,
                ),
                "too many shapes",
            ),
            // Each shape gets its own copy of a pattern or gradient...
            (
                "pattern",
                svg8(&(pattern.clone() + &many(r#"fill="url(#p)""#))),
                "too many shapes",
            ),
            (
                "gradient",
                svg8(&(gradient + &many(r#"stroke="url('#g')""#))),
                "too many shapes",
            ),
            (
                "inherited pattern",
                svg8(&format!(r#"{pattern}<g fill="url(#p)">{}</g>"#, rects(600))),
                "too many shapes",
            ),
            (
                "pattern from a style sheet",
                svg8(&format!(
                    "<style>.x {{ fill: url(#p) }}</style>{pattern}{}",
                    many(r#"class="x""#)
                )),
                "too many shapes",
            ),
            (
                "pattern from a style attribute",
                svg8(&(pattern + &many(r#"style="fill: url( #p )""#))),
                "too many shapes",
            ),
            // ...and a marker is copied to every vertex.
            (
                "marker",
                svg8(&format!(
                    r#"{marker}<path d="M0 0{}" marker-mid="url(#m)"/>"#,
                    " L1 1".repeat(500)
                )),
                "too many shapes",
            ),
            // usvg follows these until its stack overflows.
            (
                "pattern loop",
                svg8(&cycle("pattern", "fill", "url(#ID)")),
                "refers to itself",
            ),
            (
                "clip loop",
                svg8(&cycle("clipPath", "clip-path", "url(#ID)")),
                "refers to itself",
            ),
            (
                "use loop",
                svg8(
                    r##"<g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g><use href="#a"/>"##,
                ),
                "refers to itself",
            ),
        ] {
            let err = expansion(&svg).unwrap_err();
            assert!(err.contains(why), "{name}: {err}");
            let drawn = render_ico(svg.as_bytes(), Tone::Synced).unwrap_err();
            assert!(
                !drawn.transient && drawn.message.contains(why),
                "{name}: {drawn:?}"
            );
        }
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );

    // A few copies are fine.
    let svg = fan_out(2, 100);
    expansion(&svg).unwrap();
    assert!(render_ico(svg.as_bytes(), Tone::Synced).is_ok());
}

#[test]
fn exported_drawings_still_draw() {
    // As Illustrator writes them: paint and clips from classes.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
            <defs><style>.cls-1{fill:url(#linear-gradient);}.cls-2{clip-path:url(#clip-path);}</style>
            <linearGradient id="linear-gradient" x1="0" y1="0" x2="16" y2="0" gradientUnits="userSpaceOnUse">
            <stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient>
            <clipPath id="clip-path"><circle cx="8" cy="8" r="8"/></clipPath>
            <symbol id="dot" viewBox="0 0 2 2"><circle cx="1" cy="1" r="1" fill="currentColor"/></symbol></defs>
            <g class="cls-2"><rect class="cls-1" width="16" height="16"/>
            <use href="#dot" x="4" y="7" width="2" height="2"/>
            <use href="#dot" x="10" y="7" width="2" height="2"/></g>
            </svg>"##;
    expansion(svg).unwrap();
    let rgba = draw(svg, Tone::Synced, 32);
    assert_eq!(px(&rgba, 32, 0, 0)[3], 0, "clipped");
    let colors = opaque_colors(&rgba);
    assert!(colors.len() > 10, "a gradient: {}", colors.len());
    assert!(colors.contains(&GREEN), "the dots");
}

#[test]
fn filters_are_refused() {
    let start = std::time::Instant::now();
    for body in [
        // Days of work per pixel.
        r#"<filter id="f"><feTurbulence baseFrequency="0.5" numOctaves="2000000000"/></filter>
               <rect width="8" height="8" filter="url(#f)"/>"#,
        r#"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter>
               <g filter="url(#f)"><rect width="8" height="8"/></g>"#,
        r#"<rect width="8" height="8" style="filter: blur(1px)"/>"#,
        // In a pattern's content.
        r#"<filter id="f"><feFlood flood-color="red"/></filter>
               <pattern id="p" width="8" height="8" patternUnits="userSpaceOnUse">
               <rect width="8" height="8" filter="url(#f)"/></pattern>
               <rect width="8" height="8" fill="url(#p)"/>"#,
    ] {
        let err = render_ico(svg8(body).as_bytes(), Tone::Synced).unwrap_err();
        assert!(
            err.message.contains("filters") && !err.transient,
            "{body}: {err:?}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn nothing_shows_outside_the_view_box() {
    // Wide, with a rect running past it above and below.
    let wide = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16">
            <rect y="-16" width="32" height="48" fill="currentColor"/></svg>"#;
    for size in FOLDER_SIZES {
        let rgba = draw(wide, Tone::Synced, size);
        let alpha = |x, y| px(&rgba, size, x, y)[3];
        let (top, bottom) = (size / 4, size * 3 / 4);
        for x in [0, size / 2, size - 1] {
            assert_eq!(alpha(x, 0), 0, "{size}: top edge at {x}");
            assert_eq!(alpha(x, top - 1), 0, "{size}: above at {x}");
            assert_eq!(alpha(x, top), 255, "{size}: top row at {x}");
            assert_eq!(alpha(x, bottom - 1), 255, "{size}: bottom row at {x}");
            assert_eq!(alpha(x, bottom), 0, "{size}: below at {x}");
            assert_eq!(alpha(x, size - 1), 0, "{size}: bottom edge at {x}");
        }
    }
    // Tall, running past it left and right. At 20 px it spans 7.5 to
    // 12.5: the pixels it half covers keep half.
    let tall = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 40">
            <rect x="-10" width="30" height="40" fill="currentColor"/></svg>"#;
    let rgba = draw(tall, Tone::Synced, 20);
    let alpha = |x| px(&rgba, 20, x, 10)[3];
    assert_eq!((alpha(6), alpha(10), alpha(13)), (0, 255, 0));
    for x in [7, 12] {
        assert!((120..=135).contains(&alpha(x)), "{x}: {}", alpha(x));
    }
}

#[test]
fn one_drawing_at_a_time_per_repo() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">
            <rect width="8" height="8" fill="currentColor"/></svg>"#;
    let expected = render_ico(svg.as_bytes(), Tone::Synced).unwrap();
    let key = late_key(svg.as_bytes(), Tone::Synced, &FOLDER_SIZES);
    let renderer = Renderer::default();
    let late = || vec![(16, b"late".to_vec())];
    let going = |repo: &str| {
        let late = Late {
            key,
            result: None,
            given_up: true,
        };
        lock(&renderer.late).insert(repo.into(), late);
    };
    // One still going: that repo waits, others don't.
    going("a");
    let err = renderer
        .render("a", svg.as_bytes(), Tone::Synced)
        .unwrap_err();
    assert!(
        err.transient && err.message.contains("still being drawn"),
        "{err:?}"
    );
    assert_eq!(
        renderer.render("b", svg.as_bytes(), Tone::Synced),
        Ok(expected.clone())
    );
    // Past MAX_LATE of them, every repo waits.
    going("b");
    let err = renderer
        .render("c", svg.as_bytes(), Tone::Synced)
        .unwrap_err();
    assert!(
        err.transient && err.message.contains("must wait"),
        "{err:?}"
    );
    // Once one has finished, its result answers the same file and tone,
    // once; another file is drawn afresh.
    lock(&renderer.late).get_mut("a").unwrap().result = Some(Ok(late()));
    assert_eq!(
        renderer.render("a", svg.as_bytes(), Tone::Synced),
        Ok(icon::encode_ico(&late()))
    );
    assert_eq!(
        renderer.render("a", svg.as_bytes(), Tone::Synced),
        Ok(expected.clone())
    );
    lock(&renderer.late).get_mut("b").unwrap().result = Some(Ok(late()));
    assert_eq!(
        renderer
            .render("b", svg.as_bytes(), Tone::Local)
            .map(|i| i.len()),
        Ok(expected.len())
    );
    assert!(lock(&renderer.late).is_empty());
}

#[test]
fn a_drawing_that_takes_too_long_is_kept_when_it_finishes() {
    let svg = fan_out(2, 100);
    let expected = render_ico(svg.as_bytes(), Tone::Attention).unwrap();
    let renderer = Renderer::with_timeout(Duration::ZERO);
    let first = renderer.render("a", svg.as_bytes(), Tone::Attention);
    // Unless it was done at once, it is worth another try...
    if let Err(e) = first {
        assert!(e.transient && e.message.contains("too long"), "{e:?}");
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        // ...which waits for it, then gets what it drew.
        loop {
            match renderer.render("a", svg.as_bytes(), Tone::Attention) {
                Ok(ico) => {
                    assert_eq!(ico, expected);
                    break;
                }
                Err(e) => assert!(e.transient && e.message.contains("still"), "{e:?}"),
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gitstat-svg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn load_and_fingerprint() {
    let repo = temp("load");
    assert_eq!(load(&repo), Ok(None));
    assert_eq!(fingerprint(&repo), None);
    std::fs::create_dir_all(repo.join(DIR)).unwrap();
    assert_eq!(load(&repo), Ok(None));
    std::fs::write(svg_path(&repo), "<svg/>").unwrap();
    assert_eq!(load(&repo), Ok(Some(b"<svg/>".to_vec())));
    let first = fingerprint(&repo).unwrap();
    assert_eq!(first, fingerprint_of(b"<svg/>"));
    // A new drawing, a new fingerprint: every folder is drawn again.
    assert!(first.starts_with(&format!("v{RENDER_VERSION}-")), "{first}");
    assert_ne!(fingerprint_at(1, b"<svg/>"), fingerprint_at(2, b"<svg/>"));
    std::fs::write(svg_path(&repo), "<svg />").unwrap();
    let second = fingerprint(&repo).unwrap();
    assert_ne!(first, second, "new bytes, new fingerprint");
    assert_eq!(fingerprint(&repo).unwrap(), second);

    // Too big: refused unread, with a fingerprint of its own.
    let big = vec![b' '; MAX_BYTES as usize + 1];
    std::fs::write(svg_path(&repo), &big).unwrap();
    let err = load(&repo).unwrap_err();
    assert!(
        err.message.contains("over 1024 KiB") && !err.transient,
        "{err:?}"
    );
    assert!(fingerprint(&repo).unwrap().starts_with("unusable"));
    std::fs::write(svg_path(&repo), &big[1..]).unwrap();
    assert!(load(&repo).unwrap().is_some(), "exactly the limit is fine");

    // A folder named icon.svg is no icon.
    std::fs::remove_file(svg_path(&repo)).unwrap();
    std::fs::create_dir(svg_path(&repo)).unwrap();
    assert_eq!(load(&repo), Ok(None));
    let _ = std::fs::remove_dir_all(&repo);
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let dir = temp("links");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join(FILE), "<svg/>").unwrap();
    let file_link = dir.join("file-link");
    std::fs::create_dir_all(file_link.join(DIR)).unwrap();
    std::os::unix::fs::symlink(elsewhere.join(FILE), svg_path(&file_link)).unwrap();
    let dir_link = dir.join("dir-link");
    std::fs::create_dir_all(&dir_link).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir_link.join(DIR)).unwrap();
    for repo in [file_link, dir_link] {
        let err = load(&repo).unwrap_err();
        assert!(err.message.contains("links") && !err.transient, "{repo:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
