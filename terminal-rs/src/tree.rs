//! How one tab is divided into panes: a tree of splits over the unit square.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Axis {
    /// Side by side
    Horizontal,
    /// One above the other
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Fractions of the tab's area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect { x: 0., y: 0., w: 1., h: 1. };

    fn divide(self, axis: Axis, ratio: f32) -> (Rect, Rect) {
        match axis {
            Axis::Horizontal => {
                let w = self.w * ratio;
                (Rect { w, ..self }, Rect { x: self.x + w, w: self.w - w, ..self })
            }
            Axis::Vertical => {
                let h = self.h * ratio;
                (Rect { h, ..self }, Rect { y: self.y + h, h: self.h - h, ..self })
            }
        }
    }
}

/// A draggable line between two parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub axis: Axis,
    pub ratio: f32,
    /// The whole area that is being split
    pub area: Rect,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tree<T> {
    Leaf(T),
    Split { axis: Axis, ratio: f32, first: Box<Tree<T>>, second: Box<Tree<T>> },
}

impl<T: Copy + PartialEq> Tree<T> {
    /// Give half of `target` to `new`, to its right or below it.
    pub fn split(&mut self, target: T, axis: Axis, new: T) -> bool {
        match self {
            Tree::Leaf(leaf) if *leaf == target => {
                *self = Tree::Split { axis, ratio: 0.5, first: Box::new(Tree::Leaf(target)), second: Box::new(Tree::Leaf(new)) };
                true
            }
            Tree::Leaf(_) => false,
            Tree::Split { first, second, .. } => first.split(target, axis, new) || second.split(target, axis, new),
        }
    }

    /// Give the space of `target` to its neighbor, which is returned. None if
    /// `target` is the only pane.
    pub fn remove(&mut self, target: T) -> Option<T> {
        let Tree::Split { first, second, .. } = self else { return None };
        let (rest, next) = if **first == Tree::Leaf(target) {
            let next = second.panes().first()?.0;
            (std::mem::replace(&mut **second, Tree::Leaf(target)), next)
        } else if **second == Tree::Leaf(target) {
            let next = first.panes().last()?.0;
            (std::mem::replace(&mut **first, Tree::Leaf(target)), next)
        } else {
            return first.remove(target).or_else(|| second.remove(target));
        };
        *self = rest;
        Some(next)
    }

    /// The same layout with other leaves.
    pub fn map<U>(&self, leaf: &impl Fn(T) -> U) -> Tree<U> {
        match self {
            Tree::Leaf(value) => Tree::Leaf(leaf(*value)),
            Tree::Split { axis, ratio, first, second } => {
                Tree::Split { axis: *axis, ratio: *ratio, first: Box::new(first.map(leaf)), second: Box::new(second.map(leaf)) }
            }
        }
    }

    pub fn panes(&self) -> Vec<(T, Rect)> {
        let (mut panes, mut dividers) = Default::default();
        self.walk(Rect::UNIT, &mut panes, &mut dividers);
        panes
    }

    pub fn dividers(&self) -> Vec<Divider> {
        let (mut panes, mut dividers) = Default::default();
        self.walk(Rect::UNIT, &mut panes, &mut dividers);
        dividers
    }

    fn walk(&self, area: Rect, panes: &mut Vec<(T, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Tree::Leaf(leaf) => panes.push((*leaf, area)),
            Tree::Split { axis, ratio, first, second } => {
                dividers.push(Divider { axis: *axis, ratio: *ratio, area });
                let (a, b) = area.divide(*axis, *ratio);
                first.walk(a, panes, dividers);
                second.walk(b, panes, dividers);
            }
        }
    }

    /// Move a divider, numbered as in `dividers`.
    pub fn set_ratio(&mut self, divider: usize, to: f32) {
        fn visit<T>(tree: &mut Tree<T>, left: &mut usize, to: f32) -> bool {
            let Tree::Split { ratio, first, second, .. } = tree else { return false };
            if *left == 0 {
                *ratio = to;
                return true;
            }
            *left -= 1;
            visit(first, left, to) || visit(second, left, to)
        }
        visit(self, &mut { divider }, to);
    }

    /// The pane next to `from` that shares the longest edge with it.
    pub fn neighbor(&self, from: T, direction: Direction) -> Option<T> {
        let panes = self.panes();
        let a = panes.iter().find(|(pane, _)| *pane == from)?.1;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
        let mut best: Option<(T, f32)> = None;
        for (pane, b) in panes {
            let (gap, shared) = match direction {
                Direction::Left => (b.x + b.w - a.x, overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Direction::Right => (a.x + a.w - b.x, overlap(a.y, a.y + a.h, b.y, b.y + b.h)),
                Direction::Up => (b.y + b.h - a.y, overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
                Direction::Down => (a.y + a.h - b.y, overlap(a.x, a.x + a.w, b.x, b.x + b.w)),
            };
            if gap.abs() < 1e-3 && shared > 1e-3 && best.is_none_or(|(_, most)| shared > most + 1e-3) {
                best = Some((pane, shared));
            }
        }
        best.map(|(pane, _)| pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 on the left; 2 above 3 on the right
    fn sample() -> Tree<u8> {
        let mut tree = Tree::Leaf(1);
        assert!(tree.split(1, Axis::Horizontal, 2));
        assert!(tree.split(2, Axis::Vertical, 3));
        tree
    }

    #[test]
    fn panes_fill_the_area() {
        let half = Rect { w: 0.5, ..Rect::UNIT };
        let quarter = Rect { x: 0.5, y: 0., w: 0.5, h: 0.5 };
        assert_eq!(sample().panes(), [(1, half), (2, quarter), (3, Rect { y: 0.5, ..quarter })]);
    }

    #[test]
    fn neighbors_follow_the_screen() {
        let tree = sample();
        use Direction::*;
        assert_eq!(tree.neighbor(1, Right), Some(2));
        assert_eq!(tree.neighbor(2, Down), Some(3));
        assert_eq!(tree.neighbor(3, Left), Some(1));
        assert_eq!(tree.neighbor(3, Up), Some(2));
        assert_eq!(tree.neighbor(1, Left), None);
        assert_eq!(tree.neighbor(2, Right), None);
    }

    #[test]
    fn removing_gives_the_space_back() {
        let mut tree = sample();
        assert_eq!(tree.remove(2), Some(3));
        assert_eq!(tree.panes().last(), Some(&(3, Rect { x: 0.5, w: 0.5, ..Rect::UNIT })));
        assert_eq!(tree.remove(1), Some(3));
        assert_eq!(tree, Tree::Leaf(3));
        assert_eq!(tree.remove(3), None);
    }

    #[test]
    fn dividers_move_alone() {
        let mut tree = sample();
        tree.set_ratio(1, 0.25);
        let ratios: Vec<_> = tree.dividers().iter().map(|d| (d.axis, d.ratio)).collect();
        assert_eq!(ratios, [(Axis::Horizontal, 0.5), (Axis::Vertical, 0.25)]);
        assert_eq!(tree.panes()[1].1.h, 0.25);
    }
}
