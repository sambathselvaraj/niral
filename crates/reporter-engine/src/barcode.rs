use crate::model::Symbology;
use barcoders::sym::{code39::Code39, code128::Code128, ean13::EAN13};
use std::sync::Arc;

/// Bars as fractions of the barcode's box: x, y, width, height.
pub type Bars = Arc<[[f32; 4]]>;

/// Quiet zones, in modules, on each side.
const QUIET_LINEAR: usize = 10;
const QUIET_QR: usize = 4;

pub fn encode(symbology: Symbology, value: &str) -> Result<Bars, String> {
    let invalid = |name: &str| format!("\"{value}\" cannot be written as {name}");
    let modules = match symbology {
        Symbology::Qr => {
            let code = qrcode::QrCode::new(value).map_err(|_| invalid("a QR code"))?;
            return Ok(matrix(code.width(), &code.to_colors()));
        }
        // `Ɓ` selects the character set that covers all of printable ASCII.
        Symbology::Code128 => {
            Code128::new(format!("\u{181}{value}")).map_err(|_| invalid("Code 128"))?.encode()
        }
        Symbology::Code39 => Code39::new(value).map_err(|_| invalid("Code 39"))?.encode(),
        Symbology::Ean13 => EAN13::new(value).map_err(|_| invalid("EAN-13"))?.encode(),
    };
    let total = (modules.len() + 2 * QUIET_LINEAR) as f32;
    let bars = runs(modules.iter().map(|m| *m == 1))
        .map(|(start, len)| [(start + QUIET_LINEAR) as f32 / total, 0.0, len as f32 / total, 1.0]);
    Ok(bars.collect())
}

fn matrix(width: usize, colors: &[qrcode::Color]) -> Bars {
    let total = (width + 2 * QUIET_QR) as f32;
    let row_bars = colors.chunks(width).enumerate().flat_map(|(y, row)| {
        runs(row.iter().map(|c| *c == qrcode::Color::Dark)).map(move |(x, len)| {
            [
                (x + QUIET_QR) as f32 / total,
                (y + QUIET_QR) as f32 / total,
                len as f32 / total,
                1.0 / total,
            ]
        })
    });
    row_bars.collect()
}

/// Start and length of each run of dark modules.
fn runs(modules: impl Iterator<Item = bool>) -> impl Iterator<Item = (usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (i, _) in modules.enumerate().filter(|(_, dark)| *dark) {
        match found.last_mut() {
            Some((start, len)) if *start + *len == i => *len += 1,
            _ => found.push((i, 1)),
        }
    }
    found.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_rejects() {
        for (symbology, good, bad) in [
            (Symbology::Code128, "INV-2026-001", "日本"),
            (Symbology::Code39, "ABC123", "abc_"),
            (Symbology::Ean13, "750103131130", "12"),
        ] {
            let bars = encode(symbology, good).unwrap();
            assert!(bars.iter().all(|[x, _, w, _]| *x > 0.0 && x + w < 1.0));
            assert!(encode(symbology, bad).is_err(), "{bad}");
        }
        assert!(!encode(Symbology::Qr, "https://example.com").unwrap().is_empty());
    }
}
