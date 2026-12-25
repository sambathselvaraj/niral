//! Colours, formats, sizes and fonts: the many small names of an RDL file.

use crate::convert::Kind;
use reporter_engine::model::FontFamily;
use reporter_engine::units::Um;
use std::fmt::Write;

/// A text as it is written in an expression.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A length such as `1.5in`. RDL knows inches, centimetres, millimetres, points and picas.
pub fn size(text: &str) -> Option<Um> {
    let text = text.trim();
    let unit = text.len().checked_sub(2).filter(|i| text.is_char_boundary(*i))?;
    let (number, unit) = text.split_at(unit);
    let number: f64 = number.trim().parse().ok()?;
    let per_unit = match unit.to_ascii_lowercase().as_str() {
        "in" => 25_400.0,
        "cm" => 10_000.0,
        "mm" => 1_000.0,
        "pt" => 25_400.0 / 72.0,
        "pc" => 25_400.0 / 6.0,
        _ => return None,
    };
    let um = (number * per_unit).round();
    // Ten metres is far beyond any page.
    (um.abs() <= 10_000_000.0).then_some(Um(um as _))
}

pub fn points(text: &str) -> Option<f32> {
    size(text).map(|um| ((um.0 as f64) * 72.0 / 25_400.0 * 100.0).round() as f32 / 100.0)
}

/// `None` for a name nobody knows, `Some(None)` for no colour at all.
pub fn color(text: &str) -> Option<Option<String>> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 | 6 => Some(Some(text.to_ascii_lowercase())),
            // The first two digits say how opaque it is.
            8 if hex.starts_with("00") => Some(None),
            8 => Some(Some(format!("#{}", hex[2..].to_ascii_lowercase()))),
            _ => None,
        };
    }
    let name = text.to_ascii_lowercase();
    if matches!(name.as_str(), "transparent" | "no color") {
        return Some(None);
    }
    let name = name.replace("grey", "gray");
    let found = COLORS.iter().find(|(known, _)| *known == name)?;
    Some(Some(format!("#{:06x}", found.1)))
}

/// The nearest bundled family, and whether it is only a stand-in for something unknown.
pub fn font(name: &str) -> (FontFamily, bool) {
    let known = |names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(name.trim()));
    if known(&[
        "Arial",
        "Calibri",
        "Segoe UI",
        "Tahoma",
        "Verdana",
        "Helvetica",
        "Trebuchet MS",
        "Microsoft Sans Serif",
        "Arial Unicode MS",
        "Aptos",
        "Noto Sans",
    ]) {
        (FontFamily::Sans, false)
    } else if known(&[
        "Times New Roman",
        "Times",
        "Georgia",
        "Cambria",
        "Garamond",
        "Book Antiqua",
        "Palatino Linotype",
        "Noto Serif",
    ]) {
        (FontFamily::Serif, false)
    } else if known(&["Courier New", "Courier", "Consolas", "Lucida Console", "Noto Sans Mono"]) {
        (FontFamily::Mono, false)
    } else {
        (FontFamily::Sans, true)
    }
}

/// Turns a .NET format into one of Niral's.
pub fn format_string(format: &str, kind: Kind) -> Result<String, String> {
    let refuse = || Err(format!("Niral has no counterpart for the format \"{format}\""));
    let trimmed = format.trim();
    let (letter, digits) = match trimmed.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => (c, &trimmed[1..]),
        _ => ('\0', ""),
    };
    let standard =
        letter != '\0' && digits.len() <= 2 && digits.bytes().all(|b| b.is_ascii_digit());
    if standard {
        let is_date = match kind {
            Kind::Date => true,
            Kind::Int | Kind::Num => false,
            _ => digits.is_empty() && "dDtTgmMyYfsuU".contains(letter),
        };
        if is_date {
            let pattern = match letter {
                'd' | 'D' | 't' | 'g' => trimmed,
                'T' => "h:mm:ss tt",
                'f' => "MMMM d, yyyy h:mm tt",
                'F' => "MMMM d, yyyy h:mm:ss tt",
                'G' => "MM/dd/yyyy h:mm:ss tt",
                'm' | 'M' => "MMMM d",
                'y' | 'Y' => "MMMM yyyy",
                's' => "yyyy-MM-dd'T'HH:mm:ss",
                'u' => "yyyy-MM-dd HH:mm:ss",
                _ => return refuse(),
            };
            return Ok(pattern.into());
        }
        return match letter.to_ascii_uppercase() {
            upper @ ('N' | 'C' | 'P' | 'F') => Ok(format!("{upper}{digits}")),
            'G' if digits.is_empty() => Ok(String::new()),
            'D' => Ok("0".repeat(digits.parse::<usize>().unwrap_or(1).max(1))),
            _ => refuse(),
        };
    }
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if !trimmed.contains(['0', '#']) {
        if matches!(kind, Kind::Int | Kind::Num) || trimmed.contains(['K', 'z', '%', '\\', '"']) {
            return refuse();
        }
        // Fractions of a second.
        let is_text = |i: usize| trimmed[..i].matches('\'').count() % 2 == 1;
        if trimmed.match_indices(['f', 'F']).any(|(i, _)| !is_text(i)) {
            return refuse();
        }
        return Ok(trimmed.into());
    }

    // A pattern for positive, negative and zero values. Niral has one for all.
    let mut parts = trimmed.split(';');
    let positive = plain(parts.next().unwrap_or_default());
    if let Some(negative) = parts.next()
        && plain(negative) != format!("-{positive}")
    {
        return refuse();
    }
    if let Some(zero) = parts.next()
        && plain(zero) != positive
    {
        return refuse();
    }
    if positive.contains('%') {
        // Visual Basic multiplies by 100 because of the sign.
        let number = positive.trim_end_matches('%').trim_end();
        let places = number.split_once('.').map_or("", |(_, places)| places);
        let simple = number.chars().all(|c| "#0,.".contains(c)) && !places.contains('#');
        return if simple { Ok(format!("P{}", places.len())) } else { refuse() };
    }
    let start = positive.find(['0', '#']).unwrap_or(0);
    let end = positive.rfind(['0', '#']).map_or(positive.len(), |i| i + 1);
    let (whole, places) =
        positive[start..end].split_once('.').unwrap_or((&positive[start..end], ""));
    // A comma at the end divides by a thousand.
    let scales = positive[end..].starts_with(',') || whole.ends_with(',');
    let simple =
        whole.chars().all(|c| "#0,".contains(c)) && places.chars().all(|c| "#0".contains(c));
    if !simple || scales || positive[end..].contains('‰') { refuse() } else { Ok(positive) }
}

/// Without the signs that mark literal text.
fn plain(pattern: &str) -> String {
    pattern.chars().filter(|c| !matches!(c, '\'' | '"' | '\\')).collect::<String>().trim().into()
}

/// The language of the report, if Niral has it, and the currency that goes with it.
pub fn language(tag: &str) -> Option<(&'static str, &'static str)> {
    let known = [
        ("en-US", "USD"),
        ("en-GB", "GBP"),
        ("en-IN", "INR"),
        ("de-DE", "EUR"),
        ("fr-FR", "EUR"),
        ("es-ES", "EUR"),
    ];
    known.into_iter().find(|(known, _)| known.eq_ignore_ascii_case(tag.trim()))
}

static COLORS: [(&str, u32); 140] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];
