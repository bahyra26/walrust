//! PDF files with the programs of Poppler. Nothing in a file is run or followed.
use super::{MOST, PAGES, PIXELS};
use crate::model::Picture;
use crate::tool;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// A file that was read, with the height of every page in thousandths of its width.
pub struct Document {
    path: PathBuf,
    shapes: Vec<f32>,
}

pub fn read(path: &Path) -> Option<Document> {
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    // A full path never looks like an option.
    let path = std::path::absolute(path).ok()?;
    let mut ask = tool::quiet("pdfinfo");
    ask.env("LC_ALL", "C");
    ask.args(["-f", "1", "-l", &PAGES.to_string()]).arg(&path);
    let told = String::from_utf8_lossy(&tool::output(ask).ok()?).into_owned();
    Some(Document {
        path,
        shapes: shapes(&told),
    })
}

/// Reads lines such as `Page    1 size:  612 x 792 pts (letter)` and `Page    1 rot:  90`.
fn shapes(told: &str) -> Vec<f32> {
    let mut shapes: Vec<f32> = vec![];
    for line in told.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("Page") || words.next().is_none() {
            continue;
        }
        match words.next() {
            Some("size:") => {
                // "612 x 792"
                let width = words.next().and_then(|w| w.parse::<f32>().ok());
                let height = words.nth(1).and_then(|w| w.parse::<f32>().ok());
                if let (Some(width), Some(height)) = (width, height) {
                    shapes.push(height / width.max(1.));
                }
            }
            Some("rot:") => {
                let turned = words.next().is_some_and(|r| r == "90" || r == "270");
                if let Some(last) = shapes.last_mut().filter(|_| turned) {
                    *last = 1. / last.max(0.0001);
                }
            }
            _ => {}
        }
    }
    // A page as flat as a line would make the list endless or empty.
    shapes.iter().map(|s| s.clamp(0.05, 20.)).collect()
}

/// How many pages a file has; 0 if it cannot be read.
pub fn pages(path: &Path) -> u32 {
    read(path).map_or(0, |d| d.shapes.len() as u32)
}

pub fn sizes(document: &Document) -> std::io::Result<Vec<u32>> {
    let thousandths = |s: &f32| (s * 1000.).round() as u32;
    Ok(document.shapes.iter().map(thousandths).collect())
}

pub fn draw(document: &Document, page: u32, width: u32) -> Option<Picture> {
    let shape = *document.shapes.get(page as usize)?;
    let width = (width as f32).min((PIXELS / shape).sqrt()).max(1.);
    let height = (width * shape).round().max(1.);
    let number = (page + 1).to_string();
    let mut paint = tool::quiet("pdftoppm");
    paint.args(["-f", &number, "-l", &number, "-singlefile"]);
    paint.args(["-scale-to-x", &(width as u32).to_string()]);
    paint.args(["-scale-to-y", &(height as u32).to_string()]);
    paint.arg(&document.path);
    let painted = tool::output(paint).ok()?;
    let image = tool::ppm(&mut BufReader::new(painted.as_slice()))?;
    Some(Picture {
        row: 0,
        width: image.width(),
        height: image.height(),
        rgb: image.into_raw(),
        preview: false,
        full: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shapes_of_pages_are_read() {
        let told = "Pages:          2\n\
            Page    1 size:  600 x 900 pts\nPage    1 rot:   0\n\
            Page    2 size:  600 x 900 pts (A)\nPage    2 rot:   90\n";
        let shapes = shapes(told);
        assert_eq!(shapes.len(), 2);
        assert!((shapes[0] - 1.5).abs() < 0.01 && (shapes[1] - 0.667).abs() < 0.01);
    }
}
