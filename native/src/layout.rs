//! Split geometry is independent from session ownership.
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    Center,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn edge(self, x: f32, y: f32) -> Option<Edge> {
        let (x, y) = ((x - self.x) / self.w, (y - self.y) / self.h);
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return None;
        }
        Some(if x < 0.25 {
            Edge::Left
        } else if x > 0.75 {
            Edge::Right
        } else if y < 0.25 {
            Edge::Top
        } else if y > 0.75 {
            Edge::Bottom
        } else {
            Edge::Center
        })
    }
}
#[derive(Clone, Debug)]
pub struct Divider {
    pub path: Vec<bool>,
    pub area: Rect,
    pub vertical: bool,
    pub ratio: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tree {
    Leaf(usize),
    Split {
        vertical: bool,
        ratio: f32,
        a: Box<Tree>,
        b: Box<Tree>,
    },
}
impl Tree {
    pub fn pair(a: Tree, b: Tree, vertical: bool, ratio: f32) -> Self {
        Self::Split {
            vertical,
            ratio: if ratio.is_finite() {
                ratio.clamp(0.15, 0.85)
            } else {
                0.5
            },
            a: Box::new(a),
            b: Box::new(b),
        }
    }
    pub fn quad() -> Self {
        Self::pair(
            Self::pair(Self::Leaf(0), Self::Leaf(1), true, 0.5),
            Self::pair(Self::Leaf(2), Self::Leaf(3), true, 0.5),
            false,
            0.5,
        )
    }
    pub fn geometry(&self) -> (Vec<(usize, Rect)>, Vec<Divider>) {
        let mut leaves = Vec::new();
        let mut bars = Vec::new();
        self.collect(
            Rect {
                x: 0.,
                y: 0.,
                w: 1.,
                h: 1.,
            },
            vec![],
            &mut leaves,
            &mut bars,
        );
        (leaves, bars)
    }
    fn collect(
        &self,
        r: Rect,
        mut path: Vec<bool>,
        leaves: &mut Vec<(usize, Rect)>,
        bars: &mut Vec<Divider>,
    ) {
        match self {
            Self::Leaf(i) => leaves.push((*i, r)),
            Self::Split {
                vertical,
                ratio,
                a,
                b,
            } => {
                bars.push(Divider {
                    path: path.clone(),
                    area: r,
                    vertical: *vertical,
                    ratio: *ratio,
                });
                let (mut left, mut right) = (r, r);
                if *vertical {
                    left.w *= ratio;
                    right.x += left.w;
                    right.w -= left.w
                } else {
                    left.h *= ratio;
                    right.y += left.h;
                    right.h -= left.h
                }
                path.push(false);
                a.collect(left, path.clone(), leaves, bars);
                *path.last_mut().unwrap() = true;
                b.collect(right, path, leaves, bars);
            }
        }
    }
    pub fn resize(&mut self, path: &[bool], fraction: f32) {
        if let Self::Split { ratio, a, b, .. } = self {
            if let Some((&right, rest)) = path.split_first() {
                (if right { b } else { a }).resize(rest, fraction)
            } else if fraction.is_finite() {
                *ratio = fraction.clamp(0.15, 0.85)
            }
        }
    }
    pub fn insert(&mut self, at: usize, id: usize, edge: Edge) {
        match self {
            Self::Leaf(i) if *i == at => {
                let (mut a, mut b) = (Self::Leaf(*i), Self::Leaf(id));
                if matches!(edge, Edge::Left | Edge::Top) {
                    std::mem::swap(&mut a, &mut b)
                }
                *self = Self::pair(a, b, matches!(edge, Edge::Left | Edge::Right), 0.5);
            }
            Self::Split { a, b, .. } => {
                a.insert(at, id, edge);
                b.insert(at, id, edge)
            }
            _ => {}
        }
    }
    /// Pick the leaf next to the removed pane in its own split, in layout order.
    pub(crate) fn sibling(&self, id: usize) -> Option<usize> {
        let Self::Split { a, b, .. } = self else {
            return None;
        };
        match (a.as_ref(), b.as_ref()) {
            (Self::Leaf(i), other) if *i == id => Some(other.boundary_leaf(false)),
            (other, Self::Leaf(i)) if *i == id => Some(other.boundary_leaf(true)),
            _ => a.sibling(id).or_else(|| b.sibling(id)),
        }
    }
    fn boundary_leaf(&self, last: bool) -> usize {
        match self {
            Self::Leaf(i) => *i,
            Self::Split { a, b, .. } => (if last { b } else { a }).boundary_leaf(last),
        }
    }
    pub fn remove(self, id: usize) -> Option<Tree> {
        match self {
            Self::Leaf(i) if i == id => None,
            Self::Leaf(i) => Some(Self::Leaf(i - usize::from(i > id))),
            Self::Split {
                vertical,
                ratio,
                a,
                b,
            } => match (a.remove(id), b.remove(id)) {
                (Some(l), Some(r)) => Some(Self::pair(l, r, vertical, ratio)),
                (l, r) => l.or(r),
            },
        }
    }
    pub fn encode(&self, ids: &[String], path: &str) -> Value {
        match self {
            Self::Leaf(i) => {
                json!({"kind":"leaf","paneId":format!("pane-{}",ids[*i]),"tabId":ids[*i]})
            }
            Self::Split {
                vertical,
                ratio,
                a,
                b,
            } => json!({"kind":"split","axis":if *vertical{"vertical"}else{"horizontal"},
                "splitId":path,"ratio":ratio,"first":a.encode(ids,&format!("{path}a")),"second":b.encode(ids,&format!("{path}b"))}),
        }
    }
}
