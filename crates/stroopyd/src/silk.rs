//! Silk that trails behind the text cursor, longer the faster you talk. The
//! recorder window has another in `window/silk.blood`.
//!
//! It is drawn on strips as wide as the screen, one under the line you're on and
//! one under the line before. To the silk they are one endless line, so at the end
//! of a line it runs off the right and comes back in on the left.
//! Nothing here uses springs: everything eases, so it can't bounce or snap.

use std::{
    collections::VecDeque,
    f32::consts::{PI, TAU},
    ops::Range,
};
use stroopy_core::config::Size;

/// Drawn at twice the size, so it stays sharp on any screen.
pub const SCALE: usize = 2;

const THREADS: usize = 8;
/// Points along the silk. Each follows the cursor a little later than the last.
const POINTS: usize = 28;
/// How far a drop in loudness takes to travel to the tail, in frames.
const TRAVEL: usize = 35;
/// Words a minute at which the silk is shortest and longest.
const SLOW: f32 = 70.0;
const QUICK: f32 = 215.0;
/// Roughly how wide a letter is, in cursor heights.
const LETTER: f32 = 0.38;
/// How many seconds it takes to wind into a ring once you stop.
const WIND: f32 = 0.35;
/// How many seconds of speech your pace is taken from.
const PACE_OVER: f32 = 1.7;

struct Ribbon {
    color: [f32; 3],
    phase: f32,
    turns: f32,
    height: f32,
}

const fn ribbon(color: [f32; 3], phase: f32, turns: f32, height: f32) -> Ribbon {
    Ribbon {
        color,
        phase,
        turns,
        height,
    }
}

/// Low voices move the blue ribbon most, hissing sounds the orange one.
const RIBBONS: [Ribbon; 5] = [
    ribbon([0.10, 0.78, 1.00], 0.0, 1.05, 1.00),
    ribbon([0.25, 0.42, 1.00], 1.3, 1.22, 0.90),
    ribbon([0.58, 0.26, 1.00], 2.5, 1.38, 1.05),
    ribbon([1.00, 0.22, 0.78], 3.9, 1.56, 0.85),
    ribbon([1.00, 0.38, 0.22], 5.1, 1.71, 0.70),
];

/// Follows a value through three soft steps, so it starts and stops gently and
/// never overshoots.
#[derive(Clone, Copy)]
struct Soft([f32; 3]);

impl Soft {
    fn follow(&mut self, mut target: f32, secs: f32, dt: f32) -> f32 {
        let step = 1.0 - (-dt / secs).exp();
        for v in &mut self.0 {
            *v += (target - *v) * step;
            target = *v;
        }
        target
    }

    fn now(self) -> f32 {
        self.0[2]
    }
}

fn smooth(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

/// The silk itself. All lengths are in screen units, along the endless line.
struct Body {
    /// The leaf's front end. The silk waits there until the words catch up.
    leaf_end: f32,
    points: [Soft; POINTS],
    length: Soft,
    /// Speed of the front, to keep it close to the cursor.
    speed: Soft,
    /// 0 is a leaf ahead of the cursor, before any words. 1 is a tail behind it.
    tail: Soft,
    light: f32,
}

impl Body {
    /// `ahead` is the leaf's length.
    fn new(x: f32, ahead: f32) -> Self {
        Self {
            leaf_end: x + ahead,
            points: [Soft([x; 3]); POINTS],
            length: Soft([4.0; 3]),
            speed: Soft([0.0; 3]),
            tail: Soft([0.0; 3]),
            light: 0.0,
        }
    }
}

/// Where the lines of text are on the endless line.
struct Lines {
    cursor: f32,
    height: f32,
    /// Where the first words started, and whether that is only an estimate.
    start: f32,
    estimated: bool,
    /// The left and right ends of a line, as far as the cursor has shown them.
    left: f32,
    right: f32,
    /// How far along the endless line this one starts, and the one before did.
    shift: f32,
    before: Option<f32>,
}

/// The light on one strip.
#[derive(Default)]
struct Picture {
    light: Vec<[f32; 3]>,
    /// The columns drawn this time, and the time before.
    columns: Range<usize>,
    old: Range<usize>,
}

impl Picture {
    fn clear(&mut self, height: usize, columns: Range<usize>) {
        self.old = std::mem::replace(&mut self.columns, columns);
        self.light.clear();
        self.light.resize(self.columns.len() * height, [0.0; 3]);
    }

    /// Writes ARGB, already multiplied by alpha, and returns the columns that changed.
    fn write(&self, width: usize, pixels: &mut [u8]) -> Range<usize> {
        let (new, old) = (&self.columns, &self.old);
        let mut light = self.light.chunks_exact(new.len().max(1));
        for row in pixels.chunks_exact_mut(width * 4) {
            row[old.start * 4..old.end * 4].fill(0);
            let light = light.next().unwrap_or_default();
            let row = &mut row[new.start * 4..new.end * 4];
            for (pixel, light) in row.chunks_exact_mut(4).zip(light) {
                let [r, g, b] = light.map(|v| (v.min(1.0) * 255.0) as u8);
                pixel.copy_from_slice(&[b, g, r, r.max(g).max(b)]);
            }
        }
        match (old.is_empty(), new.is_empty()) {
            (true, _) => new.clone(),
            (_, true) => old.clone(),
            _ => old.start.min(new.start)..old.end.max(new.end),
        }
    }
}

pub struct Silk {
    /// Size of each strip, in pixels.
    pub width: usize,
    pub height: usize,
    scale: f32,
    heard: [f32; 5],
    /// Latest first.
    levels: VecDeque<[f32; 5]>,
    flow: f32,
    /// Seconds since you stopped talking, and since the finished text went in.
    busy: f32,
    landed: Option<f32>,
    lines: Option<Lines>,
    body: Option<Body>,
    text: String,
    /// Letters that are new since the cursor last moved, from the start of a word.
    fresh_letters: usize,
    /// The same, without the part of that word that was there already.
    new_letters: usize,
    words: usize,
    /// You took words back or restored some, and the cursor hasn't moved yet.
    rewound: bool,
    /// How hard it is running back, or on if above 0. Fades quickly.
    pull: f32,
    words_per_sec: f32,
    pace: Soft,
    /// The strip under this line, and the one under the line before.
    here: Picture,
    above: Picture,
}

impl Silk {
    /// `width` is the strip's, in screen units.
    pub fn new(size: Size, width: usize) -> Self {
        let scale = match size {
            Size::Small => 1.0,
            Size::Medium => 1.35,
            Size::Large => 1.75,
        };
        Self {
            width: width * SCALE,
            height: (26.0 * scale) as usize * SCALE,
            scale,
            heard: [0.0; 5],
            levels: VecDeque::from([[0.0; 5]]),
            flow: 0.0,
            busy: 0.0,
            landed: None,
            lines: None,
            body: None,
            text: String::new(),
            fresh_letters: 0,
            new_letters: 0,
            words: 0,
            rewound: false,
            pull: 0.0,
            words_per_sec: 0.0,
            pace: Soft([0.0; 3]),
            here: Picture::default(),
            above: Picture::default(),
        }
    }

    /// Takes one set of loudness bands, low to high, 0 to 1.
    pub fn hear(&mut self, bands: &[f32]) {
        let size = (bands.len() / RIBBONS.len()).max(1);
        for (heard, part) in self.heard.iter_mut().zip(bands.chunks(size)) {
            let mean = part.iter().sum::<f32>() / part.len() as f32;
            // Room noise sits near 0.3, so start from there.
            *heard = ((mean - 0.3) * 2.2).clamp(0.0, 1.0);
        }
    }

    /// Takes everything said so far, to work out how fast you're talking.
    pub fn say(&mut self, text: &str) {
        // The cursor follows a moment after the words, which puts the start too far
        // left. It has caught up by the time they change again.
        let letters = self.text.chars().count();
        if let Some(lines) = &mut self.lines {
            let start = lines.cursor - letters as f32 * lines.height * LETTER;
            let first_words = lines.estimated && lines.before.is_none() && letters < 30;
            if first_words && text != self.text && start > lines.start {
                (lines.start, lines.left) = (start, start);
            }
        }
        let same = text.chars().zip(self.text.chars());
        let same = same.take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8());
        let same = same.sum::<usize>();
        let word = text[..same].rfind(' ').map_or(0, |space| space + 1);
        self.fresh_letters = self.fresh_letters.max(text[word..].chars().count());
        self.new_letters = self.new_letters.max(text[same..].chars().count());
        text.clone_into(&mut self.text);
        let words = text.split_whitespace().count();
        // Live words get rewritten, so the count can also fall.
        if self.words > 0 {
            self.words_per_sec += words.saturating_sub(self.words) as f32 / PACE_OVER;
        }
        self.words = if self.rewound {
            words
        } else {
            self.words.max(words)
        };
    }

    /// You took a word back, or restored one.
    pub fn rewind(&mut self, back: bool) {
        self.rewound = true;
        self.pull = if back { -1.0 } else { 1.0 };
    }

    /// Takes where the cursor is along the strip, and how tall it is. True if it
    /// is on another line now.
    pub fn cursor(&mut self, x: f32, height: f32) -> bool {
        // The ring stays where it is while it opens.
        if self.landed.is_some() {
            return false;
        }
        let Some(lines) = &mut self.lines else {
            // Many apps only say once the first words are in, so count back over them.
            let letters = self.text.chars().count();
            let start = (x - letters as f32 * height * LETTER).max(0.0);
            self.lines = Some(Lines {
                cursor: x,
                height,
                start,
                estimated: letters > 0,
                left: start,
                right: x,
                shift: 0.0,
                before: None,
            });
            return false;
        };
        if x == lines.cursor {
            return false;
        }
        let shift = lines.shift;
        // About how wide the new words are, give or take the font.
        let added = self.fresh_letters as f32 * height * LETTER;
        let back = lines.cursor - x;
        if back > 60.0 && back > added {
            // Onto the next line. If you started partway along this one, where
            // lines begin is a guess: somewhere before the last word.
            if x < lines.left {
                let word = self.text.split_whitespace().next_back().unwrap_or("");
                let word = word.chars().count() as f32 * height * LETTER;
                lines.left = (x - (word + added.max(word)) / 2.0).max(0.0);
            }
            // The new words that aren't on this line were the end of the last one.
            let new = self.new_letters as f32 * height * LETTER;
            let stayed = (new - (x - lines.left)).clamp(0.0, 200.0);
            lines.right = lines.right.max(lines.cursor + stayed);
            lines.before = Some(lines.shift);
            lines.shift += lines.right - lines.left;
        } else if let (Some(before), true) = (
            lines.before.or(self
                .rewound
                .then_some(lines.shift - (lines.right - lines.left))),
            -back > 60.0 + 2.0 * added,
        ) {
            // A rewritten word pulled it back up a line, or you took one back.
            lines.shift = before;
            lines.before = None;
        }
        self.rewound = false;
        lines.cursor = x;
        lines.right = lines.right.max(x);
        (self.fresh_letters, self.new_letters) = (0, 0);
        lines.shift != shift
    }

    /// The finished text is in, so the ring opens and fades.
    pub fn land(&mut self) {
        self.landed.get_or_insert(0.0);
    }

    /// Draws one frame. `dt` is the time since the last one, in seconds. Returns
    /// the columns that changed under this line, and under the line before.
    pub fn draw(
        &mut self,
        dt: f32,
        calm: bool,
        here: &mut [u8],
        above: &mut [u8],
    ) -> [Range<usize>; 2] {
        self.ease(dt, calm);
        self.paint();
        [
            self.here.write(self.width, here),
            self.above.write(self.width, above),
        ]
    }

    fn ease(&mut self, dt: f32, calm: bool) {
        self.busy = if calm { self.busy + dt } else { 0.0 };
        if let Some(landed) = &mut self.landed {
            *landed += dt;
        }
        let mut level = self.levels[0];
        for (level, heard) in level.iter_mut().zip(self.heard) {
            let heard = if calm { 0.0 } else { heard };
            // Swells and settles, rather than twitching with every syllable.
            let secs = if heard > *level { 0.16 } else { 0.55 };
            *level += (heard - *level) * (1.0 - (-dt / secs).exp());
        }
        self.levels.push_front(level);
        self.levels.truncate(TRAVEL + 1);
        let loud = (level[0] + level[1] + level[2]) / 3.0;
        self.flow += dt * (0.75 + loud * 1.1 + self.pull * 9.0);
        self.pull *= (-dt / 0.12).exp();
        self.words_per_sec *= (-dt / PACE_OVER).exp();
        let pace = self.pace.follow(self.words_per_sec * 60.0, 0.3, dt);

        let Some(lines) = &self.lines else { return };
        let cursor = lines.cursor + lines.shift;
        let ahead = 58.0 * self.scale;
        let fresh = self.words == 0 && self.landed.is_none();
        let body = self.body.get_or_insert_with(|| Body::new(cursor, ahead));
        body.tail.follow(f32::from(u8::from(!fresh)), 0.11, dt);
        // The first words run through the leaf, which then becomes the tail.
        let front = cursor.max(body.leaf_end);
        let before = body.points[0].now();
        for (i, point) in body.points.iter_mut().enumerate() {
            let u = i as f32 / (POINTS - 1) as f32;
            point.follow(front, 0.08 + 0.12 * smooth(u), dt);
        }
        let head = body.points[0].now();
        if dt > 0.0 {
            body.speed.follow((head - before) / dt, 0.07, dt);
        }
        // Winding it in takes care of the length once you've stopped.
        if !calm {
            let length = if fresh {
                ahead
            } else {
                let quick = smooth((pace - SLOW) / (QUICK - SLOW));
                self.scale.sqrt() * (62.0 + 268.0 * quick)
            };
            let room = head - (lines.start - 6.0);
            body.length.follow(length.min(room).max(4.0), 0.12, dt);
        }
        body.light += (1.0 - body.light) * (1.0 - (-dt / 0.13).exp());
    }

    fn paint(&mut self) {
        let height = self.height;
        let (Some(body), Some(lines)) = (&self.body, &self.lines) else {
            return;
        };
        let landed = self.landed.map_or(0.0, |secs| smooth(secs / 0.4));
        let light = body.light * (1.0 - landed);
        let cursor = lines.cursor + lines.shift;
        let behind = (cursor - body.points[0].now()).max(0.0);
        let near = (body.speed.now().max(0.0) * 0.208).min(behind);
        let length = body.length.now();
        // Once you stop, the cursor reels it in.
        let reel = smooth(self.busy / 0.12);
        let wind = smooth(self.busy / WIND);
        let wound = wind * (length + 4.0);
        let line: [f32; POINTS] = std::array::from_fn(|i| {
            let u = i as f32 / (POINTS - 1) as f32;
            let free = body.points[i].now() - u * length + near * (1.0 - 0.5 * smooth(u * 1.1));
            free + (cursor - (u * length - wound) - free) * reel
        });
        let (tail_end, head) = (line[POINTS - 1], line[0]);
        let head = if reel > 0.0 {
            head.min(cursor + (head - cursor) * (1.0 - reel))
        } else {
            head
        };

        let limit = self.width as f32;
        let pixel = move |x: f32| (x * SCALE as f32).clamp(0.0, limit);
        let columns = |from: f32, to: f32| {
            let range = pixel(from) as usize..pixel(to).ceil() as usize;
            if range.len() < 2 || light < 0.01 {
                0..0
            } else {
                range
            }
        };
        let ring = Ring::new(self.scale, self.landed.map_or(0.0, |secs| secs / 0.4));
        // This line starts here on the endless one.
        let turn = lines.before.map(|_| lines.shift + lines.left);
        let from = turn.map_or(tail_end, |turn| tail_end.max(turn - 6.0)) - lines.shift;
        let mut here = columns(from, head - lines.shift);
        if reel > 0.0 {
            let around = columns(lines.cursor - ring.reach, lines.cursor + ring.reach);
            here = if here.is_empty() {
                around
            } else {
                here.start.min(around.start)..here.end.max(around.end)
            };
        }
        self.here.clear(height, here);
        let above = match (lines.before, turn) {
            (Some(before), Some(turn)) if tail_end < turn => {
                columns(tail_end - before, head.min(turn + 6.0) - before)
            }
            _ => 0..0,
        };
        self.above.clear(height, above);

        let tail = Tail {
            line: &line,
            head,
            leaf: 1.0 - body.tail.now(),
            levels: &self.levels,
            flow: self.flow,
            scale: self.scale,
            height,
            light: light * (1.0 - wind),
            bottom: ring.middle + ring.radius,
            reel,
        };
        let turn = turn.unwrap_or(f32::MIN);
        tail.paint(&mut self.here, lines.shift, |x| {
            smooth((x - turn + 6.0) / 18.0)
        });
        if let Some(before) = lines.before {
            tail.paint(&mut self.above, before, |x| smooth((turn + 6.0 - x) / 18.0));
        }
        if reel > 0.0 {
            let spin = self.busy * 7.5;
            ring.paint(
                &mut self.here,
                height,
                lines.cursor,
                wound,
                spin,
                reel * light,
            );
        }
    }
}

/// Everything about the free part of the silk that is the same on both lines.
struct Tail<'a> {
    line: &'a [f32; POINTS],
    head: f32,
    leaf: f32,
    levels: &'a VecDeque<[f32; 5]>,
    flow: f32,
    scale: f32,
    height: usize,
    light: f32,
    /// Where it meets the ring, and how much it is being pulled there.
    bottom: f32,
    reel: f32,
}

impl Tail<'_> {
    /// `shift` is where the line of text starts, and `edge` fades it at the ends.
    fn paint(&self, picture: &mut Picture, shift: f32, edge: impl Fn(f32) -> f32) {
        let Self { line, scale, .. } = *self;
        let room = 7.2 * scale;
        let mut last = [[None; THREADS]; RIBBONS.len()];
        let mut i = 0;
        let wide = picture.columns.len();
        for column in (0..wide).rev() {
            let x = (picture.columns.start + column) as f32 / SCALE as f32 + shift;
            if x > self.head || x < line[POINTS - 1] {
                continue;
            }
            while i + 2 < POINTS && line[i + 1] > x {
                i += 1;
            }
            let part = ((line[i] - x) / (line[i] - line[i + 1]).max(0.01)).clamp(0.0, 1.0);
            let u = (i as f32 + part) / (POINTS - 1) as f32;
            let leaf = (u * PI).sin().max(0.0);
            let shape = leaf.powf(0.8) * self.leaf
                + smooth(u / 0.3) * (1.0 - u).powf(0.6) * 1.12 * (1.0 - self.leaf);
            let ends = leaf.powf(0.8) * self.leaf
                + (u * 9.0).min(1.0) * (1.0 - u).powf(0.8) * (1.0 - self.leaf);
            let light = ends * self.light * edge(x);
            let drop = 5.5 * scale * (smooth(u * 1.3) * (1.0 - self.leaf) + 0.5 * leaf * self.leaf);
            let pull = self.reel * (1.0 - ((self.head - x) / (40.0 * scale)).clamp(0.0, 1.0));
            let then = (u * TRAVEL as f32) as usize;
            let levels = self.levels[then.min(self.levels.len() - 1)];
            for ((ribbon, level), last) in RIBBONS.iter().zip(levels).zip(&mut last) {
                // Always a little alive, so silence still looks like listening.
                let push = (0.34 + level * 2.5) * ribbon.height * 1.4;
                let reach = shape * room * (1.0 - (-push).exp());
                // Quiet ribbons lie on top of each other, which would add up to white.
                let spread = 0.3 + 0.7 * (reach / (room * 0.5)).min(1.0);
                // The folds stay put on the page while the silk passes over them.
                let turns = 0.7 + 0.3 * ribbon.turns / 1.38;
                let angle = x / (150.0 * scale) * TAU * turns + self.flow * 1.7 + ribbon.phase;
                for (k, last) in last.iter_mut().enumerate() {
                    let f = k as f32 / (THREADS - 1) as f32;
                    let wave = reach * (angle + 1.2 * f).sin() * (0.32 + f * 0.78);
                    let y = 3.0 + drop + room * 0.45 + wave;
                    let y = (y + (self.bottom - y) * pull) * SCALE as f32;
                    let half = if k == THREADS - 1 { 1.1 } else { 0.6 };
                    let from = last.replace(y).unwrap_or(y);
                    let column = Column {
                        light: &mut picture.light,
                        x: column,
                        wide,
                        height: self.height,
                    };
                    let light = light * spread * (0.12 + 0.66 * f * f * f);
                    column.stroke(from, y, half, ribbon.color, light);
                }
            }
        }
    }
}

/// What the silk winds into while the text is finished. It opens when it lands.
struct Ring {
    middle: f32,
    radius: f32,
    scale: f32,
    open: f32,
    /// How far from the middle it can get.
    reach: f32,
}

impl Ring {
    /// `open` goes from 0 to 1 as it lands.
    fn new(scale: f32, open: f32) -> Self {
        let left = 1.0 - open.clamp(0.0, 1.0);
        Self {
            middle: 12.0 * scale,
            radius: 6.6 * scale,
            scale,
            open: 1.0 + 0.35 * (1.0 - left * left * left),
            reach: 14.0 * scale,
        }
    }

    /// `wound` is how much silk is on it, and `x` is where its middle goes.
    fn paint(
        &self,
        picture: &mut Picture,
        height: usize,
        x: f32,
        wound: f32,
        spin: f32,
        light: f32,
    ) {
        let around = TAU * self.radius;
        let steps = (around.min(wound) * 1.5) as usize;
        let left = picture.columns.start as f32;
        let wide = picture.columns.len();
        for (i, ribbon) in RIBBONS.iter().enumerate() {
            let i = i as f32;
            for k in 0..THREADS {
                let f = k as f32 / (THREADS - 1) as f32;
                let radius = (self.radius + (i * 0.35 + (f - 0.5) * 1.6) * self.scale) * self.open;
                let mut last = None;
                for step in 0..=steps {
                    let along = step as f32 / 1.5;
                    let lap = along / around;
                    let angle = PI / 2.0 + (wound - along) / self.radius + spin + i * 0.22;
                    // Not quite round, so it keeps moving like cloth.
                    let radius = radius * (1.0 + 0.05 * (angle * 3.0 + i).sin());
                    let at = [
                        (x + angle.cos() * radius) * SCALE as f32 - left,
                        (self.middle + angle.sin() * radius) * SCALE as f32,
                    ];
                    let from = last.replace(at);
                    let fade = (lap * 12.0).min(1.0) * (0.2 + 1.2 * (1.0 - lap).max(0.0));
                    let half = if k == THREADS - 1 { 1.1 } else { 0.6 };
                    if let Some(from) = from {
                        let light = light * fade * (0.05 + 0.26 * f * f);
                        dab(
                            &mut picture.light,
                            [wide, height],
                            from,
                            at,
                            half,
                            ribbon.color,
                            light,
                        );
                    }
                }
            }
        }
    }
}

/// A short piece of line in any direction.
fn dab(
    picture: &mut [[f32; 3]],
    [wide, height]: [usize; 2],
    a: [f32; 2],
    b: [f32; 2],
    half: f32,
    color: [f32; 3],
    light: f32,
) {
    let span = |k: usize, end: usize| {
        let from = (a[k].min(b[k]) - half - 1.0).max(0.0) as usize;
        from..((a[k].max(b[k]) + half + 1.0).max(0.0) as usize + 1).min(end)
    };
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dy).max(0.001);
    for y in span(1, height) {
        for x in span(0, wide) {
            let (px, py) = (x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]);
            // Each pixel belongs to one piece, so the joins don't show.
            let along = (px * dx + py * dy) / length;
            if along < 0.0 || along >= length {
                continue;
            }
            let off = (px * dy - py * dx).abs() / length;
            let covered = (half + 0.5 - off).clamp(0.0, 1.0);
            for (sum, c) in picture[y * wide + x].iter_mut().zip(color) {
                *sum += c * light * covered;
            }
        }
    }
}

/// One column of the picture.
struct Column<'a> {
    light: &'a mut [[f32; 3]],
    x: usize,
    wide: usize,
    height: usize,
}

impl Column<'_> {
    /// The part of a line that runs from height `a` to height `b` here.
    fn stroke(self, a: f32, b: f32, half: f32, color: [f32; 3], light: f32) {
        let (top, bottom) = (a.min(b) - half, a.max(b) + half);
        // A steep line covers more pixels, so each gets less light.
        let light = light * (0.35 + 0.65 * half * 2.0 / (bottom - top));
        for y in top.max(0.0) as usize..(bottom.ceil().max(0.0) as usize).min(self.height) {
            let covered = bottom.min(y as f32 + 1.0) - top.max(y as f32);
            for (sum, c) in self.light[y * self.wide + self.x].iter_mut().zip(color) {
                *sum += c * light * covered.max(0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;

    /// Talks for some seconds into a box 900 wide, checking it only ever glides on.
    fn talk(words_a_minute: f32, secs: usize) -> Silk {
        let mut silk = Silk::new(Size::Small, 1000);
        silk.cursor(20.0, 20.0);
        let (mut text, mut said, mut front) = (String::new(), 0, 20.0);
        for frame in 0..secs * 60 {
            let words = (frame as f32 / 60.0 * words_a_minute / 60.0) as usize;
            if words > said {
                said = words;
                text.push_str("words ");
                silk.say(&text);
                silk.cursor(20.0 + (words * 45 % 880) as f32, 20.0);
            }
            silk.ease(FRAME, false);
            let head = silk.body.as_ref().unwrap().points[0].now();
            assert!(head >= front - 0.01, "it slid back");
            assert!(head - front < 12.0, "it jumped");
            front = head;
        }
        silk
    }

    fn length(silk: &Silk) -> f32 {
        silk.body.as_ref().unwrap().length.now()
    }

    #[test]
    fn talking_faster_makes_it_longer() {
        let [slow, usual, fast] = [50.0, 140.0, 230.0].map(|pace| length(&talk(pace, 8)));
        assert!(slow < 80.0, "{slow}");
        assert!(
            slow + 40.0 < usual && usual + 40.0 < fast,
            "{slow} {usual} {fast}"
        );
    }

    #[test]
    fn it_carries_on_over_the_end_of_a_line() {
        // The 20th word starts the second line.
        let mut silk = talk(230.0, 6);
        assert!(silk.lines.as_ref().unwrap().before.is_some());
        assert!(length(&silk) > 200.0);
        silk.paint();
        assert!(silk.above.columns.len() > 100 && silk.here.columns.len() > 40);
        // It has left the first line once you stop and it winds in.
        for _ in 0..30 {
            silk.ease(FRAME, true);
        }
        silk.paint();
        assert!(silk.above.columns.is_empty());
        assert!(silk.here.columns.len() < 80);
    }
}
