//! Compares the sample reports with approved output in `fixtures/expected`.
//! After a deliberate change, run with `UPDATE_EXPECTED=1` and review the images.
//! Needs `pdftoppm` from poppler-utils.

mod common;

use common::{fixture, fixture_path, input};
use reporter_engine::text::Fonts;
use std::fs;
use std::path::Path;
use std::process::Command;

const DPI: &str = "50";
/// Average difference per pixel, out of 255. Allows for other versions of poppler.
const TOLERANCE: f64 = 1.0;

fn updating() -> bool {
    std::env::var_os("UPDATE_EXPECTED").is_some()
}

fn check(name: &str) {
    let (report, data) = fixture(name);
    let fonts = Fonts::bundled();
    let (list, warnings) = reporter_engine::layout(&report, input(&data, &fonts)).unwrap();
    assert_eq!(warnings, []);
    let expected = fixture_path(&format!("expected/{name}.txt"));
    let dump = list.dump();
    if updating() {
        fs::write(&expected, &dump).unwrap();
    }
    let approved = fs::read_to_string(&expected).unwrap();
    let difference = approved.lines().zip(dump.lines()).position(|(a, b)| a != b);
    assert!(approved == dump, "{name}: layout differs from line {difference:?}");

    // The equivalent script prints the same.
    let script = reporter_engine::script::write(&report);
    let run_at = input(&data, &fonts).run_at;
    let scripted =
        reporter_engine::declare(&script, &report.name, run_at, &Default::default()).unwrap();
    let (list_of_script, _) = reporter_engine::layout(&scripted, input(&data, &fonts)).unwrap();
    assert!(list_of_script.dump() == dump, "{name}: the script prints something else");

    let first = reporter_engine::render(&report, input(&data, &fonts)).unwrap().pdf;
    let second = reporter_engine::render(&report, input(&data, &fonts)).unwrap().pdf;
    assert!(first == second, "{name}: the PDF is not reproducible");

    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let pdf = folder.join(format!("{name}.pdf"));
    fs::write(&pdf, first).unwrap();
    for page in 1..=list.pages.len() {
        let number = page.to_string();
        let out = folder.join(format!("{name}-{page}"));
        let status = Command::new("pdftoppm")
            .args(["-r", DPI, "-gray", "-png", "-singlefile", "-f", &number, "-l", &number])
            .args([&pdf, &out])
            .status()
            .expect("pdftoppm from poppler-utils is needed for this test");
        assert!(status.success());
        let actual = out.with_file_name(format!("{name}-{page}.png"));
        let expected = fixture_path(&format!("expected/{name}-{page}.png"));
        if updating() {
            fs::copy(&actual, &expected).unwrap();
        }
        let (a, b) = (pixels(&actual), pixels(&expected));
        assert_eq!(a.len(), b.len(), "{name} page {page}: the size changed");
        let total: u64 = a.iter().zip(&b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        let average = total as f64 / a.len() as f64;
        assert!(
            average < TOLERANCE,
            "{name} page {page} differs by {average:.2}: {}",
            actual.display()
        );
    }
}

fn pixels(path: &Path) -> Vec<u8> {
    let file = std::io::BufReader::new(fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buffer).unwrap();
    buffer
}

#[test]
fn invoice() {
    check("invoice");
}

#[test]
fn charts() {
    check("charts");
}

#[test]
fn grouped() {
    check("grouped");
}

#[test]
fn matrix() {
    check("matrix");
}
