//! Split panes: the layout of one tab as a binary tree of splits whose
//! leaves are terminals. Pure geometry, independent of GPUI; the workspace
//! renders it and maps the normalized rectangles to pixels.

pub type PaneId = u64;

/// Smallest share either side of a split keeps (keyboard resizing; mouse
/// drags clamp by pixels instead).
pub const MIN_RATIO: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side, divided by a vertical line.
    Horizontal,
    /// Stacked, divided by a horizontal line.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }

    /// Towards the end of the axis (right or down)?
    fn forward(self) -> bool {
        matches!(self, Direction::Right | Direction::Down)
    }
}

/// A rectangle in the unit square (the tab's terminal area is 1 × 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };

    /// The two parts of this rectangle on either side of a split.
    fn split(self, axis: Axis, ratio: f32) -> (Rect, Rect) {
        match axis {
            Axis::Horizontal => {
                let w = self.w * ratio;
                (
                    Rect { w, ..self },
                    Rect {
                        x: self.x + w,
                        w: self.w - w,
                        ..self
                    },
                )
            }
            Axis::Vertical => {
                let h = self.h * ratio;
                (
                    Rect { h, ..self },
                    Rect {
                        y: self.y + h,
                        h: self.h - h,
                        ..self
                    },
                )
            }
        }
    }
}

/// A divider, for drawing and dragging it.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    /// Which child to take at each split from the root (`false` = first).
    pub path: Vec<bool>,
    pub axis: Axis,
    pub ratio: f32,
    /// The area the split divides.
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split {
        axis: Axis,
        /// Share of the first child, in `MIN_RATIO..=1 - MIN_RATIO`.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    #[cfg(test)]
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    #[cfg(test)]
    fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    pub fn is_leaf(&self) -> bool {
        matches!(self, Node::Leaf(_))
    }

    fn first_leaf(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { first, .. } => first.first_leaf(),
        }
    }

    fn last_leaf(&self) -> PaneId {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { second, .. } => second.last_leaf(),
        }
    }

    /// Split pane `target` in half; `new` takes the half on side `side`.
    pub fn split(&mut self, target: PaneId, new: PaneId, side: Direction) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                let (a, b) = if side.forward() {
                    (target, new)
                } else {
                    (new, target)
                };
                *self = Node::Split {
                    axis: side.axis(),
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(a)),
                    second: Box::new(Node::Leaf(b)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split(target, new, side) || second.split(target, new, side)
            }
        }
    }

    /// Remove pane `target`; its sibling takes the space. Returns the pane
    /// to focus next (the one nearest to where `target` was), or `None` if
    /// `target` is not here or is the only pane.
    pub fn remove(&mut self, target: PaneId) -> Option<PaneId> {
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        if **first == Node::Leaf(target) {
            let sibling = std::mem::replace(second.as_mut(), Node::Leaf(target));
            *self = sibling;
            return Some(self.first_leaf());
        }
        if **second == Node::Leaf(target) {
            let sibling = std::mem::replace(first.as_mut(), Node::Leaf(target));
            *self = sibling;
            return Some(self.last_leaf());
        }
        first.remove(target).or_else(|| second.remove(target))
    }

    /// Every pane with its rectangle inside `rect`.
    pub fn layout(&self, rect: Rect) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        self.layout_into(rect, &mut out);
        out
    }

    fn layout_into(&self, rect: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, rect)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = rect.split(*axis, *ratio);
                first.layout_into(a, out);
                second.layout_into(b, out);
            }
        }
    }

    /// Every divider, outermost first.
    pub fn dividers(&self) -> Vec<Divider> {
        let mut out = Vec::new();
        self.dividers_into(Rect::UNIT, &mut Vec::new(), &mut out);
        out
    }

    fn dividers_into(&self, rect: Rect, path: &mut Vec<bool>, out: &mut Vec<Divider>) {
        if let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            out.push(Divider {
                path: path.clone(),
                axis: *axis,
                ratio: *ratio,
                rect,
            });
            let (a, b) = rect.split(*axis, *ratio);
            path.push(false);
            first.dividers_into(a, path, out);
            path.pop();
            path.push(true);
            second.dividers_into(b, path, out);
            path.pop();
        }
    }

    /// Set the ratio of the split at `path` (see [`Divider::path`]).
    pub fn set_ratio(&mut self, path: &[bool], value: f32) {
        let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return;
        };
        match path.split_first() {
            None => *ratio = value.clamp(MIN_RATIO, 1. - MIN_RATIO),
            Some((false, rest)) => first.set_ratio(rest, value),
            Some((true, rest)) => second.set_ratio(rest, value),
        }
    }

    /// The pane next to `from` in direction `dir`: of the panes touching
    /// that edge, the one closest to the middle of `from`'s edge.
    pub fn neighbor(&self, from: PaneId, dir: Direction) -> Option<PaneId> {
        const EPS: f32 = 1e-4;
        let panes = self.layout(Rect::UNIT);
        let (_, f) = *panes.iter().find(|(id, _)| *id == from)?;
        let fc = (f.x + f.w / 2., f.y + f.h / 2.);
        panes
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|&(id, r)| {
                // Touching edge, overlap along it, and distance from the
                // middle of `from`'s edge to the candidate's span.
                let (touch, overlap, off) = match dir {
                    Direction::Left => (
                        r.x + r.w - f.x,
                        span(f.y, f.h, r.y, r.h),
                        dist(fc.1, r.y, r.h),
                    ),
                    Direction::Right => (
                        f.x + f.w - r.x,
                        span(f.y, f.h, r.y, r.h),
                        dist(fc.1, r.y, r.h),
                    ),
                    Direction::Up => (
                        r.y + r.h - f.y,
                        span(f.x, f.w, r.x, r.w),
                        dist(fc.0, r.x, r.w),
                    ),
                    Direction::Down => (
                        f.y + f.h - r.y,
                        span(f.x, f.w, r.x, r.w),
                        dist(fc.0, r.x, r.w),
                    ),
                };
                (touch.abs() < EPS && overlap > EPS).then_some((id, off))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Move the divider nearest to `pane` on `dir`'s axis by `step` (a
    /// share of the whole tab) in direction `dir`.
    pub fn resize(&mut self, pane: PaneId, dir: Direction, step: f32) -> bool {
        let Some(path) = self.path_to(pane) else {
            return false;
        };
        // Innermost split on that axis among the pane's ancestors.
        let dividers = self.dividers();
        let Some(d) = dividers
            .iter()
            .filter(|d| d.axis == dir.axis() && path.starts_with(&d.path))
            .max_by_key(|d| d.path.len())
        else {
            return false;
        };
        let size = match d.axis {
            Axis::Horizontal => d.rect.w,
            Axis::Vertical => d.rect.h,
        };
        let delta = step / size.max(f32::EPSILON);
        let ratio = if dir.forward() {
            d.ratio + delta
        } else {
            d.ratio - delta
        };
        let path = d.path.clone();
        self.set_ratio(&path, ratio);
        true
    }

    fn path_to(&self, pane: PaneId) -> Option<Vec<bool>> {
        match self {
            Node::Leaf(id) => (*id == pane).then(Vec::new),
            Node::Split { first, second, .. } => {
                let (side, mut path) = first
                    .path_to(pane)
                    .map(|p| (false, p))
                    .or_else(|| second.path_to(pane).map(|p| (true, p)))?;
                path.insert(0, side);
                Some(path)
            }
        }
    }
}

/// Length of the overlap of `[a, a + al]` and `[b, b + bl]`.
fn span(a: f32, al: f32, b: f32, bl: f32) -> f32 {
    ((a + al).min(b + bl) - a.max(b)).max(0.)
}

/// Distance from `p` to `[b, b + bl]`.
fn dist(p: f32, b: f32, bl: f32) -> f32 {
    if p < b {
        b - p
    } else if p > b + bl {
        p - (b + bl)
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 | 2 over 3:
    /// ```text
    /// +---+---+
    /// |   | 2 |
    /// | 1 +---+
    /// |   | 3 |
    /// +---+---+
    /// ```
    fn three() -> Node {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, Direction::Right));
        assert!(n.split(2, 3, Direction::Down));
        n
    }

    #[test]
    fn split_and_layout() {
        let n = three();
        assert_eq!(n.leaves(), vec![1, 2, 3]);
        let rects = n.layout(Rect::UNIT);
        assert_eq!(
            rects[0],
            (
                1,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 0.5,
                    h: 1.
                }
            )
        );
        assert_eq!(
            rects[2],
            (
                3,
                Rect {
                    x: 0.5,
                    y: 0.5,
                    w: 0.5,
                    h: 0.5
                }
            )
        );
        assert!(!Node::Leaf(1).clone().split(9, 2, Direction::Down));
    }

    #[test]
    fn split_left_and_up_put_the_new_pane_first() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, Direction::Left));
        assert!(n.split(1, 3, Direction::Up));
        // 2 | (3 over 1)
        assert_eq!(n.leaves(), vec![2, 3, 1]);
        assert_eq!(n.neighbor(2, Direction::Right), Some(3));
        assert_eq!(n.neighbor(3, Direction::Down), Some(1));
    }

    #[test]
    fn remove_gives_space_to_sibling() {
        let mut n = three();
        // 2's sibling is 3, which takes its place and gets focus.
        assert_eq!(n.remove(2), Some(3));
        assert_eq!(n.leaves(), vec![1, 3]);
        assert_eq!(n.layout(Rect::UNIT)[1].1.h, 1.);
        assert_eq!(n.remove(3), Some(1));
        assert_eq!(n, Node::Leaf(1));
        // The last pane is not removed here; the tab closes instead.
        assert_eq!(n.remove(1), None);
        assert_eq!(n.remove(7), None);
    }

    #[test]
    fn removing_a_first_child_focuses_the_nearest_leaf() {
        let mut n = three();
        // 1's sibling is the 2/3 column; its first leaf is next to 1.
        assert_eq!(n.remove(1), Some(2));
        assert_eq!(n.leaves(), vec![2, 3]);
    }

    #[test]
    fn neighbors() {
        let n = three();
        assert_eq!(n.neighbor(1, Direction::Right), Some(2));
        assert_eq!(n.neighbor(1, Direction::Left), None);
        assert_eq!(n.neighbor(2, Direction::Down), Some(3));
        assert_eq!(n.neighbor(3, Direction::Up), Some(2));
        assert_eq!(n.neighbor(3, Direction::Left), Some(1));
        assert_eq!(n.neighbor(2, Direction::Left), Some(1));
        assert_eq!(n.neighbor(2, Direction::Up), None);
        assert_eq!(n.neighbor(9, Direction::Up), None);
    }

    #[test]
    fn neighbor_prefers_the_pane_beside_the_middle() {
        // 1 on the left, three stacked on the right; 1's middle is beside
        // the lower half of the right column's upper part.
        let mut n = Node::Leaf(1);
        n.split(1, 2, Direction::Right);
        n.split(2, 3, Direction::Down);
        n.split(3, 4, Direction::Down); // 2: 0..0.5, 3: 0.5..0.75, 4: 0.75..1
        // Both 2 and 3 touch y = 0.5; either is right.
        let right = n.neighbor(1, Direction::Right);
        assert!(matches!(right, Some(2 | 3)));
        n.set_ratio(&[true], 0.3); // 2: 0..0.3, 3: 0.3..0.65, 4: 0.65..1
        assert_eq!(n.neighbor(1, Direction::Right), Some(3));
    }

    #[test]
    fn dividers_and_ratios() {
        let mut n = three();
        let d = n.dividers();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].path, Vec::<bool>::new());
        assert_eq!(d[0].axis, Axis::Horizontal);
        assert_eq!(d[1].path, vec![true]);
        assert_eq!(d[1].rect.x, 0.5);
        n.set_ratio(&[], 0.25);
        assert_eq!(n.layout(Rect::UNIT)[1].1.x, 0.25);
        n.set_ratio(&[], 2.);
        assert_eq!(n.dividers()[0].ratio, 1. - MIN_RATIO);
    }

    #[test]
    fn keyboard_resize_moves_the_nearest_divider() {
        let mut n = three();
        // From 3, Up/Down moves the 2|3 divider; Left/Right the outer one.
        assert!(n.resize(3, Direction::Up, 0.1));
        assert!((n.dividers()[1].ratio - 0.4).abs() < 1e-6);
        assert!(n.resize(3, Direction::Left, 0.1));
        assert!((n.dividers()[0].ratio - 0.4).abs() < 1e-6);
        // 1 has no vertical divider.
        assert!(!n.resize(1, Direction::Down, 0.1));
        assert!(!Node::Leaf(1).resize(1, Direction::Left, 0.1));
    }
}
