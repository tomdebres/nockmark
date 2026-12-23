//! A ranked run's share image, 1200 × 630: its hardware, its rate, and its attempts
//! as the field of dots its page draws. A link to `/zk/8` shows this one, at
//! `/zk/8/share.png`.
//!
//! It is drawn here and not with an image library, because this program verifies
//! runs: the picture is squares on whole pixels and four lines of text. The letters
//! are cells of two sheets made from the site's font ahead of time
//! (`scripts/share-glyphs.py`), and `miniz_oxide` packs the result.
//!
//! Runs are timed on the machine that draws, so [`Images`] draws one at a time, off
//! the async threads, with a rest after each.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use tokio::sync::Semaphore;

const WIDTH: usize = 1200;
const HEIGHT: usize = 630;
/// The left and right margin.
const SIDE: usize = 50;
/// The room for the field: this wide, and `DOWN` from `TOP`.
const ACROSS: usize = WIDTH - 2 * SIDE;
const TOP: usize = 200;
const DOWN: usize = 344;

/// The page's dark colours: `--bg`, `--ink` and `--dim` in site.css, `--ink` at half
/// strength for a dot, and white for a win, as in the site's own share image.
const PAPER: [u8; 3] = [0x0d, 0x0d, 0x0c];
const INK: [u8; 3] = [0xe8, 0xe6, 0xe1];
const DIM: [u8; 3] = [0x96, 0x93, 0x8c];
const DOT: [u8; 3] = [0x7b, 0x7a, 0x76];
const WIN: [u8; 3] = [0xff, 0xff, 0xff];

/// A pixel is a place in the palette: the paper, `STEPS` from it to the ink, as many
/// to the dim ink (a letter's edge is somewhere between), a dot and a win.
const STEPS: u8 = 15;
const INK_AT: u8 = 0;
const DIM_AT: u8 = STEPS;
const DOT_AT: u8 = 2 * STEPS + 1;
const WIN_AT: u8 = 2 * STEPS + 2;

/// Attempts are read off the last winning number. Past this many times the expected
/// ones it isn't a count: `MOST` in numbers.js, which says why.
const MOST: f64 = 4.0;

/// A run's attempts as dots, each the same number of attempts, and the dots its wins
/// fall on: `dots` in numbers.js, held to this by test/run-fields.json.
#[derive(Debug, PartialEq)]
struct Field {
    count: usize,
    wins: Vec<usize>,
}

impl Field {
    /// `wins` are the winning attempts' numbers, ascending; one is expected every
    /// `per_win` attempts, which are `per` dots. None when they can't be a count.
    fn new(wins: &[u64], per_win: f64, per: usize) -> Option<Self> {
        let last = *wins.last()?;
        let most = MOST * wins.len() as f64 * per_win;
        if !(per_win.is_finite() && wins.is_sorted() && last as f64 + 1.0 <= most) {
            return None;
        }
        let dot = |attempt: u64| (attempt as f64 / (per_win / per as f64)).floor() as usize;
        Some(Self { count: dot(last) + 1, wins: wins.iter().map(|&w| dot(w)).collect() })
    }

    /// The widest spacing, up to 14 px, at which all of it fits.
    fn pitch(&self) -> Option<usize> {
        (4..=14).rev().find(|pitch| self.count.div_ceil(ACROSS / pitch) * pitch <= DOWN)
    }
}

/// What a run's image shows. It has no rank and no earnings: those change after a
/// link is shared.
pub struct Picture {
    /// `RTX 4090`: what the sender typed, so it can hold anything.
    name: String,
    /// `7.66M hashes/s`.
    rate: String,
    /// `zk run 8`.
    run: String,
    accepted_ms: u64,
    field: Field,
    pitch: usize,
}

impl Picture {
    /// None for a run without a field: one whose winning numbers aren't a count, or
    /// with more wins than there is room for.
    pub fn new(
        name: String,
        rate: String,
        run: String,
        accepted_ms: u64,
        wins: &[u64],
        per_win: f64,
    ) -> Option<Self> {
        // 256 dots for each expected win, as on a phone, and fewer for a run so
        // unlucky that they would be too close to see in a small preview.
        let (field, pitch) = [(256, 6), (128, 6), (64, 4)].into_iter().find_map(|(per, least)| {
            let field = Field::new(wins, per_win, per)?;
            let pitch = field.pitch().filter(|&pitch| pitch >= least)?;
            Some((field, pitch))
        })?;
        Some(Self { name, rate, run, accepted_ms, field, pitch })
    }

    /// The picture as a PNG: about 12 KB, in 2 or 3 ms and 1.4 MB.
    pub fn png(&self) -> Vec<u8> {
        let mut sheet = Sheet::new();
        let run = format!("nockmark {}", self.run);
        let at = sheet.right(37, &run);
        let reported = ", reported";
        let room = (at - SIDE) / SMALL.advance - reported.len() - 2;
        let end = sheet.text(&SMALL, SIDE, 37, INK_AT, &legible(&self.name, room));
        sheet.text(&SMALL, end, 37, DIM_AT, reported);
        // Its first letter starts further into its cell than a small one does.
        sheet.text(&LARGE, SIDE - 3, 76, INK_AT, &self.rate);
        sheet.field(&self.field, self.pitch);
        // One standard deviation, 1/√wins: `spread` in numbers.js.
        let luck = 100.0 / (self.field.wins.len() as f64).sqrt();
        sheet.text(&SMALL, SIDE, 560, DIM_AT, &format!("verified, luck ±{luck:.0}%"));
        sheet.right(560, &day(self.accepted_ms));
        sheet.png()
    }
}

/// `text` in the characters there are, `most` of them or fewer. A question mark
/// stands for any others, however many come together.
fn legible(text: &str, most: usize) -> String {
    let mut out: Vec<char> = Vec::new();
    for c in text.chars() {
        let c = match c {
            c if c.is_whitespace() => ' ',
            c if SMALL_CHARS.contains(c) => c,
            _ => '?',
        };
        if !(" ?".contains(c) && out.last() == Some(&c)) {
            out.push(c);
        }
    }
    if out.len() > most {
        out.truncate(most.saturating_sub(1));
        out.push('…');
    }
    out.into_iter().collect()
}

/// The UTC day `ms` is in, as the page writes it: `13 nov 2026`.
fn day(ms: u64) -> String {
    const MONTHS: [&str; 12] =
        ["mar", "apr", "may", "jun", "jul", "aug", "sept", "oct", "nov", "dec", "jan", "feb"];
    // Counted from 1 March of year 0, so that a leap day is the last of its year.
    let days = ms / 86_400_000 + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * month + 2) / 5 + 1;
    let year = era * 400 + year + u64::from(month >= 10);
    format!("{date} {} {year}", MONTHS[month as usize])
}

/// The picture's pixels, a byte each, in rows that start with the 0 a PNG wants
/// there: this one is stored as it is.
struct Sheet(Vec<u8>);

impl Sheet {
    fn new() -> Self {
        Self(vec![0; (1 + WIDTH) * HEIGHT])
    }

    /// `length` pixels of row `y`, from `x`.
    fn row(&mut self, x: usize, y: usize, length: usize) -> &mut [u8] {
        &mut self.0[y * (1 + WIDTH) + 1 + x..][..length]
    }

    fn square(&mut self, x: usize, y: usize, side: usize, colour: u8) {
        for y in y..y + side {
            self.row(x, y, side).fill(colour);
        }
    }

    /// Rows of dots, left to right, top to bottom, then each win as a square, with the
    /// dots next to it cleared: whole ones, never part of one.
    fn field(&mut self, field: &Field, pitch: usize) {
        let (cols, dot) = (ACROSS / pitch, (pitch * 34 / 100).max(2));
        let at = |i: usize| (SIDE + i % cols * pitch, TOP + i / cols * pitch);
        for (x, y) in (0..field.count).map(at) {
            self.square(x, y, dot, DOT_AT);
        }
        let over = (pitch * 7 / 10).max(6);
        for (over, colour) in [(over.next_multiple_of(pitch), 0), (over, WIN_AT)] {
            for (x, y) in field.wins.iter().map(|&i| at(i)) {
                self.square(x - over, y - over, dot + 2 * over, colour);
            }
        }
    }

    /// `text` from `x`, in cells whose top is at `y`. Gives back where it ends.
    fn text(&mut self, glyphs: &Glyphs, mut x: usize, y: usize, colour: u8, text: &str) -> usize {
        for c in text.chars() {
            let cell = glyphs.chars.iter().position(|&g| g == c);
            for (row, from) in cell.into_iter().flat_map(|cell| glyphs.cell(cell)).enumerate() {
                for (to, &step) in self.row(x, y + row, glyphs.width).iter_mut().zip(from) {
                    if step > 0 {
                        *to = colour + step;
                    }
                }
            }
            x += glyphs.advance;
        }
        x
    }

    /// `text`, small and dim, up to the right margin. Gives back where it starts.
    fn right(&mut self, y: usize, text: &str) -> usize {
        let x = WIDTH - SIDE - text.chars().count() * SMALL.advance;
        self.text(&SMALL, x, y, DIM_AT, text);
        x
    }

    fn png(&self) -> Vec<u8> {
        let steps = |to: [u8; 3]| {
            (1..=u32::from(STEPS)).map(move |step| {
                std::array::from_fn(|i| {
                    let (from, to, steps) = (u32::from(PAPER[i]), u32::from(to[i]), u32::from(STEPS));
                    ((from * (steps - step) + to * step) / steps) as u8
                })
            })
        };
        let palette: Vec<[u8; 3]> =
            std::iter::once(PAPER).chain(steps(INK)).chain(steps(DIM)).chain([DOT, WIN]).collect();
        let [width, height] = [WIDTH, HEIGHT].map(|side| (side as u32).to_be_bytes());
        // 8 bits a pixel, each a place in the palette, and not interlaced.
        let header = [&width[..], &height, &[8, 3, 0, 0, 0]].concat();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, data) in [
            (b"IHDR", header),
            (b"PLTE", palette.concat()),
            (b"IDAT", miniz_oxide::deflate::compress_to_vec_zlib(&self.0, 6)),
            (b"IEND", Vec::new()),
        ] {
            let named = [name, &data[..]].concat();
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(&named);
            png.extend(crc32(&named).to_be_bytes());
        }
        png
    }
}

/// The checksum at the end of each piece of a PNG.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| (crc >> 1) ^ (0xedb8_8320 * (crc & 1)))
    })
}

// The characters of each sheet, in its order. scripts/share-glyphs.py reads these two.
const SMALL_CHARS: &str = r#" !"$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\]^_`abcdefghijklmnopqrstuvwxyz{|}~#…±·×é–—’"#;
const LARGE_CHARS: &str = r#" .0123456789kMBTPEAC/hase"#;

static SMALL: LazyLock<Glyphs> =
    LazyLock::new(|| Glyphs::read(SMALL_CHARS, 18, include_bytes!("../static/glyphs-small.png")));
static LARGE: LazyLock<Glyphs> =
    LazyLock::new(|| Glyphs::read(LARGE_CHARS, 52, include_bytes!("../static/glyphs-large.png")));

/// The letters of one size: a row of cells, one for each of `chars`.
struct Glyphs {
    chars: Vec<char>,
    width: usize,
    /// From one letter to the next: less than a cell for the large ones, which the
    /// page sets tighter too.
    advance: usize,
    /// How much of each pixel is letter, in `STEPS`.
    sheet: Vec<u8>,
}

impl Glyphs {
    /// Read a sheet, which is always our own file: a greyscale PNG whose rows are
    /// stored as they are, in one piece after its 33 bytes of header.
    fn read(chars: &str, advance: usize, png: &[u8]) -> Self {
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let (across, packed) = (number(16), &png[41..41 + number(33)]);
        let rows = miniz_oxide::inflate::decompress_to_vec_zlib(packed).expect("a sheet unpacks");
        let sheet = rows.chunks_exact(1 + across).flat_map(|row| &row[1..]).map(|v| v / 17).collect();
        let chars: Vec<char> = chars.chars().collect();
        Self { width: across / chars.len(), chars, advance, sheet }
    }

    /// The rows of a cell, from the top.
    fn cell(&self, cell: usize) -> impl Iterator<Item = &[u8]> {
        self.sheet.chunks_exact(self.width).skip(cell).step_by(self.chars.len())
    }
}

/// The images drawn so far, and the one place more are drawn.
pub struct Images {
    kept: Mutex<VecDeque<(String, Bytes)>>,
    turn: Arc<Semaphore>,
    wait: Duration,
    rest: Duration,
}

/// How many images are kept, of about 12 KB each.
const KEPT: usize = 64;

impl Default for Images {
    /// At one drawing a quarter of a second, a flood of requests for images that
    /// aren't kept takes a few hundredths of one core.
    fn default() -> Self {
        Self::new(Duration::from_secs(2), Duration::from_millis(250))
    }
}

impl Images {
    fn new(wait: Duration, rest: Duration) -> Self {
        Self { kept: Mutex::default(), turn: Arc::new(Semaphore::new(1)), wait, rest }
    }

    /// The image at `path`: the kept one, or what `draw` makes when its turn comes.
    /// None when that takes longer than `wait`, or when `draw` panics.
    pub async fn get(
        self: &Arc<Self>,
        path: &str,
        draw: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> Option<Bytes> {
        if let Some(png) = self.kept(path) {
            return Some(png);
        }
        let turn = tokio::time::timeout(self.wait, self.turn.clone().acquire_owned()).await.ok()?.ok()?;
        // Drawn while this one waited.
        if let Some(png) = self.kept(path) {
            return Some(png);
        }
        let (images, path) = (self.clone(), path.to_owned());
        // The turn goes with the drawing: a client that gives up doesn't end it early.
        tokio::task::spawn_blocking(move || {
            let png = Bytes::from(draw());
            let mut kept = images.kept.lock().unwrap();
            kept.truncate(KEPT - 1);
            kept.push_front((path, png.clone()));
            drop(kept);
            tokio::spawn(async move {
                tokio::time::sleep(images.rest).await;
                drop(turn);
            });
            png
        })
        .await
        .ok()
    }

    fn kept(&self, path: &str) -> Option<Bytes> {
        let kept = self.kept.lock().unwrap();
        kept.iter().find(|(p, _)| p == path).map(|(_, png)| png.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    const TIER: f64 = 536_870_912.0;

    fn picture(name: &str, wins: &[u64], per_win: f64) -> Option<Picture> {
        let (rate, run) = ("7.66M hashes/s".to_owned(), "zk run 8".to_owned());
        Picture::new(name.to_owned(), rate, run, 1_794_535_942_536, wins, per_win)
    }

    /// `k` wins, evenly spread over `luck` times the expected attempts.
    fn spread(k: u64, luck: f64) -> Vec<u64> {
        (1..=k).map(|i| (i as f64 * luck * TIER) as u64 - 1).collect()
    }

    /// A PNG's pixels, as places in its palette, once its header is the right one.
    fn pixels(png: &[u8]) -> Vec<Vec<u8>> {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x04\xb0\0\0\x02\x76\x08\x03\0\0\0"));
        let at = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let length = u32::from_be_bytes(png[at - 4..at].try_into().unwrap()) as usize;
        let rows = miniz_oxide::inflate::decompress_to_vec_zlib(&png[at + 4..][..length]).unwrap();
        assert_eq!(rows.len(), 1201 * 630);
        rows.chunks(1201).map(|row| row[1..].to_vec()).collect()
    }

    /// The page's script is held to the same file: test/numbers.test.mjs.
    #[test]
    fn fields_and_days_are_the_ones_the_page_has() {
        #[derive(serde::Deserialize)]
        struct Listed {
            per_win: f64,
            wins: Vec<u64>,
            accepted: u64,
            day: String,
            count: usize,
            dots: Vec<usize>,
        }
        let listed: Vec<Listed> =
            serde_json::from_str(include_str!("../../test/run-fields.json")).unwrap();
        assert!(listed.len() > 10);
        for l in listed {
            let field = Field { count: l.count, wins: l.dots };
            assert_eq!(Field::new(&l.wins, l.per_win, 256), Some(field));
            assert_eq!(day(l.accepted), l.day);
        }
        for (ms, written) in [
            (0, "1 jan 1970"),
            (1_790_726_400_000, "30 sept 2026"),
            (1_798_761_599_000, "31 dec 2026"),
            (1_798_761_600_000, "1 jan 2027"),
            (1_835_395_200_000, "29 feb 2028"),
            (1_835_481_600_000, "1 mar 2028"),
            (4_107_542_400_000, "1 mar 2100"),
        ] {
            assert_eq!(day(ms), written);
        }
    }

    #[test]
    fn a_run_without_a_count_has_no_image() {
        assert!(picture("hw", &spread(16, 4.0), TIER).is_some());
        let past = |wins: &[u64], per_win| assert!(picture("hw", wins, per_win).is_none(), "{wins:?}");
        past(&spread(16, 4.001), TIER);
        past(&[u64::MAX], TIER);
        past(&[], TIER);
        past(&[5, 3], TIER);
        past(&[1, 2], f64::INFINITY);
        past(&[1, 2], f64::NAN);
        past(&[1, 2], 0.0);
        // More wins than there is room for.
        past(&spread(100_000, 1.0), TIER);
    }

    #[test]
    fn every_win_is_lit_and_inside_the_picture() {
        for k in [1, 16, 64] {
            for luck in [0.01, 0.5, 0.75, 1.0, 1.8, 2.5, 4.0] {
                let picture = picture("hw", &spread(k, luck), TIER).unwrap();
                let rows = pixels(&picture.png());
                let (field, pitch) = (&picture.field, picture.pitch);
                for &win in &field.wins {
                    let (x, y) = (50 + win % (1100 / pitch) * pitch, 200 + win / (1100 / pitch) * pitch);
                    assert_eq!(rows[y][x], WIN_AT, "k {k}, luck {luck}, dot {win}");
                }
                // Between the rate and the line at the foot, and off both sides.
                let lit = |x: usize, y: usize| rows[y][x] >= DOT_AT;
                for (y, x) in (0..630).flat_map(|y| (0..1200).map(move |x| (y, x))) {
                    assert!(!lit(x, y) || ((188..556).contains(&y) && (38..1162).contains(&x)), "{x}, {y}");
                }
                // A dot near a win is whole or gone.
                let dot = (pitch * 34 / 100).max(2);
                let dots = rows.iter().flatten().filter(|&&p| p == DOT_AT).count();
                assert_eq!(dots % (dot * dot), 0, "k {k}, luck {luck}: part of a dot");
            }
        }
    }

    /// A name is what its sender typed: it takes its own place in the first line and
    /// no more, whatever it holds.
    #[test]
    fn no_name_reaches_past_its_place() {
        let plain = pixels(&picture("", &spread(16, 1.0), TIER).unwrap().png());
        let long = "W".repeat(128);
        let names = [&*long, "RTX 4090", "\0\n\t\u{1b}[31m", "显卡", "🦀🦀🦀", "e\u{301}\u{301}\u{301}", "\u{202e}0904"];
        for name in names {
            let rows = pixels(&picture(name, &spread(16, 1.0), TIER).unwrap().png());
            for (y, (row, plain)) in rows.iter().zip(&plain).enumerate() {
                let x = if (37..74).contains(&y) { 1150 - 17 * 18 - 18 } else { 0 };
                assert!(row[x..] == plain[x..], "{name:?} is in row {y}");
            }
        }
        for (name, most, shown) in [
            ("RTX 4090", 8, "RTX 4090"),
            ("RTX 4090", 7, "RTX 40…"),
            ("RTX 4090", 0, "…"),
            ("英特尔 i9-14900K", 99, "? i9-14900K"),
            ("a \u{a0}\t b🦀🦀c", 99, "a b?c"),
            ("", 9, ""),
        ] {
            assert_eq!(legible(name, most), shown);
        }
    }

    /// Both sheets hold what the lists say, and a rate needs nothing else.
    #[test]
    fn every_letter_has_a_cell() {
        for (glyphs, size) in [(&*SMALL, (18, 37)), (&*LARGE, (56, 114))] {
            assert_eq!((glyphs.width, glyphs.cell(0).count()), size);
            for (i, c) in glyphs.chars.iter().enumerate() {
                let inked = glyphs.cell(i).flatten().any(|&step| step > 0);
                assert_eq!(inked, *c != ' ', "{c:?}");
                assert!(glyphs.cell(i).flatten().all(|&step| step <= STEPS));
            }
        }
        assert!("0123456789.kMBTPE hashes/s MAC/s".chars().all(|c| LARGE.chars.contains(&c)));
    }

    fn images(wait: u64, rest: u64) -> Arc<Images> {
        Arc::new(Images::new(Duration::from_millis(wait), Duration::from_millis(rest)))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn images_are_drawn_once_and_one_at_a_time() {
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static ALL: AtomicUsize = AtomicUsize::new(0);
        let images = images(10_000, 0);
        let ask = |i: usize| {
            let images = images.clone();
            async move {
                images.get(&format!("/zk/{}", i % 8), move || {
                    assert_eq!(NOW.fetch_add(1, SeqCst), 0, "two at once");
                    ALL.fetch_add(1, SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    NOW.fetch_sub(1, SeqCst);
                    vec![(i % 8) as u8]
                }).await
            }
        };
        let asked: Vec<_> = (0..64).map(|i| tokio::spawn(ask(i))).collect();
        // Clients that give up, one of them while its image is being drawn.
        asked[0].abort();
        tokio::time::sleep(Duration::from_millis(3)).await;
        asked[1].abort();
        for (i, asked) in asked.into_iter().enumerate().skip(2) {
            assert_eq!(asked.await.unwrap().as_deref(), Some(&[(i % 8) as u8][..]));
        }
        assert_eq!(ALL.load(SeqCst), 8);
    }

    #[tokio::test]
    async fn a_busy_or_broken_drawing_gives_no_image() {
        let images = images(20, 60_000);
        assert!(images.get("/zk/1", || panic!("a drawing that fails")).await.is_none());
        assert_eq!(images.get("/zk/2", || vec![2]).await.unwrap(), vec![2]);
        // Resting now: what is kept is still there, and a new one isn't drawn.
        assert_eq!(images.get("/zk/2", || unreachable!()).await.unwrap(), vec![2]);
        assert!(images.get("/zk/3", || vec![3]).await.is_none());
    }

    #[tokio::test]
    async fn no_more_images_are_kept_than_there_is_room_for() {
        let images = images(1_000, 0);
        for i in 0..KEPT + 10 {
            images.get(&format!("/zk/{i}"), || vec![0]).await.unwrap();
        }
        assert_eq!(images.kept.lock().unwrap().len(), KEPT);
        assert!(images.kept("/zk/9").is_none() && images.kept("/zk/10").is_some());
    }
}
