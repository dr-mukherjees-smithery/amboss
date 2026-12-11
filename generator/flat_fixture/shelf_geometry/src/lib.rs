//! Where a shelf's books stand: pure functions a shell calls synchronously
//! (`#[amboss::shell_fn]`) – once per frame while a book is dragged – and
//! the types they take and return; and the app's constants
//! (`#[amboss::shell_start]`, [`constants`]). No model: a function here is
//! one of its arguments alone.

pub mod constants;

use std::collections::HashSet;
use std::fmt;

use amboss_capabilities::clock::ClockEffects;

/// A point on the shelf's front, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A book's front.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// A factor above zero: made by its validating function only, so a shell's
/// factor is checked by it.
#[amboss::validated(by = try_new)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    factor: f64,
}

impl Scale {
    pub fn try_new(factor: f64) -> Result<Self, ScaleRefused> {
        if factor.is_finite() && factor > 0.0 {
            Ok(Self { factor })
        } else {
            Err(ScaleRefused)
        }
    }

    pub fn factor(&self) -> f64 {
        self.factor
    }
}

/// A factor of zero, below it, or no number.
#[derive(Debug, Clone, PartialEq)]
pub struct ScaleRefused;

impl fmt::Display for ScaleRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a scale is a number above zero")
    }
}

/// How far the shelf's books reach: scalars in, a scalar out.
#[amboss::shell_fn]
pub fn shelf_width(books: u32, spine: f64) -> f64 {
    f64::from(books) * spine
}

/// `point`, `by` times as far from the shelf's corner: an argument its
/// validating function may refuse.
#[amboss::shell_fn]
pub fn scaled(point: Point, by: Scale) -> Point {
    Point {
        x: point.x * by.factor(),
        y: point.y * by.factor(),
    }
}

/// A book's cover while it is lifted at a corner: what a shell draws of
/// it, frame by frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Lift {
    pub target: Point,
    pub is_flat: bool,
    pub progress: f64,
    pub fold_point: Point,
    pub fold_normal: Point,
    pub resting: Vec<Point>,
    pub lifted: Vec<Point>,
    pub flap: Vec<Point>,
    pub back: Turn,
}

/// An affine transform, as a shell's canvas takes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

/// The cover of `size` lifted at `corner`, the corner pulled to `target`:
/// a table with vectors of structs out, the size of a page curl's frame.
#[amboss::shell_fn]
pub fn lift(size: Size, corner: Point, target: Point) -> Lift {
    let pulled = Point {
        x: target.x - corner.x,
        y: target.y - corner.y,
    };
    let reach = pulled.x.hypot(pulled.y);
    let diagonal = size.width.hypot(size.height);
    let progress = if diagonal > 0.0 {
        (reach / diagonal).min(1.0)
    } else {
        0.0
    };
    let fold_point = Point {
        x: corner.x + pulled.x / 2.0,
        y: corner.y + pulled.y / 2.0,
    };
    let fold_normal = if reach > 0.0 {
        Point {
            x: pulled.x / reach,
            y: pulled.y / reach,
        }
    } else {
        Point { x: 0.0, y: 0.0 }
    };
    let corners = [
        Point { x: 0.0, y: 0.0 },
        Point {
            x: size.width,
            y: 0.0,
        },
        Point {
            x: size.width,
            y: size.height,
        },
        Point {
            x: 0.0,
            y: size.height,
        },
    ];
    Lift {
        target,
        is_flat: reach == 0.0,
        progress,
        fold_point,
        fold_normal,
        resting: corners.to_vec(),
        lifted: vec![corner, fold_point, target],
        flap: corners
            .iter()
            .map(|at| Point {
                x: at.x + pulled.x * progress,
                y: at.y + pulled.y * progress,
            })
            .collect(),
        back: Turn {
            a: 1.0 - progress,
            b: fold_normal.y,
            c: -fold_normal.y,
            d: 1.0 - progress,
            tx: pulled.x,
            ty: pulled.y,
        },
    }
}

/// The edit a shown shelf stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stamp {
    Shelved(u64),
    Edited(u64),
}

/// What a shelf's editor stands on, and the stamps it moved past: a value
/// the shell holds between its calls and passes in and out – its fields
/// private, made of a shell's bytes by its validating function.
#[amboss::validated(by = from_parts)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorBase {
    stamp: Option<Stamp>,
    left: HashSet<Stamp>,
}

impl EditorBase {
    pub fn from_parts(stamp: Option<Stamp>, left: HashSet<Stamp>) -> Self {
        Self { stamp, left }
    }

    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }
}

/// An editor's own edit: the base it stands on from now on, and the stamp
/// the edit was made on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub base: EditorBase,
    pub made_on: Stamp,
}

/// The editor's edit `number` on `base`: the value in, the new value out –
/// nothing is kept between the calls.
#[amboss::shell_fn]
pub fn edited(base: EditorBase, number: u64) -> Edited {
    let made_on = base.stamp.unwrap_or(Stamp::Shelved(0));
    let mut left = base.left;
    left.insert(made_on);
    Edited {
        base: EditorBase {
            stamp: Some(Stamp::Edited(number)),
            left,
        },
        made_on,
    }
}

/// The later of the stamps `left` and `right` – an edit is later than any
/// shelving, of two alike the greater number: unions named as keywords
/// flatc's Swift code escapes, which the `.fbs` names `amboss_left` and
/// `amboss_right`.
#[amboss::shell_fn]
pub fn later(left: Stamp, right: Stamp) -> Stamp {
    let rank = |stamp: Stamp| match stamp {
        Stamp::Shelved(number) => (0, number),
        Stamp::Edited(number) => (1, number),
    };
    if rank(right) > rank(left) {
        right
    } else {
        left
    }
}

/// Whether a shelf pulled with `pulled` is news to the editor on `base`:
/// a borrowed value, lent by the dispatcher.
#[amboss::shell_fn]
pub fn takes(base: &EditorBase, pulled: Stamp) -> bool {
    base.stamp
        .is_none_or(|stamp| pulled != stamp && !base.left.contains(&pulled))
}

/// A sheet as it lies. Its fields are named as what a typed layer names
/// besides – the Dart libraries the layer imports as `$core`, `$typed` and
/// `$flat`, Kotlin's package roots `kotlin`, `java` and `com` –, so each
/// layer is seen to take them. A struct, written inline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    pub flat: bool,
    pub core: u8,
    pub typed: u16,
    pub kotlin: i8,
    pub java: i16,
    pub com: i32,
}

/// Sheets wrapped together: the same names on a table – a struct, a list
/// of them, a string, a list of strings, an `Option`, a scalar.
#[derive(Debug, Clone, PartialEq)]
pub struct Wrapping {
    pub flat: Sheet,
    pub core: Vec<Sheet>,
    pub typed: String,
    pub kotlin: Vec<String>,
    pub java: Option<u32>,
    pub com: u64,
}

/// `flat` wrapped `core` times, labelled `typed`: the same names as a
/// function's parameters.
#[amboss::shell_fn]
pub fn wrapped(
    flat: Sheet,
    core: u32,
    typed: &str,
    kotlin: Vec<String>,
    java: Option<u32>,
    com: u64,
) -> Wrapping {
    Wrapping {
        flat,
        core: (0..core).map(|_| flat).collect(),
        typed: typed.to_string(),
        kotlin,
        java,
        com,
    }
}

/// A shelf of no parts.
#[derive(Debug, Clone, PartialEq)]
pub struct NoParts;

impl fmt::Display for NoParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a shelf has at least one part")
    }
}

/// The width of one of the shelf's `parts`: a function that may fail.
#[amboss::shell_fn]
pub fn part_width(width: f64, parts: u32) -> Result<f64, NoParts> {
    if parts == 0 {
        Err(NoParts)
    } else {
        Ok(width / f64::from(parts))
    }
}

/// The titles' first letters, `separator` between them: a borrowed slice
/// and a borrowed string in, a string out.
#[amboss::shell_fn]
pub fn initials(titles: &[String], separator: &str) -> String {
    titles
        .iter()
        .filter_map(|title| title.chars().next())
        .map(String::from)
        .collect::<Vec<_>>()
        .join(separator)
}

/// The spot of `spots` nearest to `to`, none of none: a function without
/// a value for some arguments.
#[amboss::shell_fn]
pub fn nearest(spots: Vec<Point>, to: Point) -> Option<Point> {
    spots.into_iter().min_by(|a, b| {
        let near = |at: &Point| (at.x - to.x).hypot(at.y - to.y);
        near(a).total_cmp(&near(b))
    })
}

/// The shelf's corner: a function without parameters.
#[amboss::shell_fn]
pub fn corner() -> Point {
    Point { x: 0.0, y: 0.0 }
}

/// How long a book born at `born_ms` has stood: a function that takes a
/// capability by its inline methods – lent by whoever calls the
/// dispatcher, not passed by the shell.
#[amboss::shell_fn]
pub fn stood_ms(born_ms: i64, clock: &impl ClockEffects) -> i64 {
    clock.now_ms() - born_ms
}
