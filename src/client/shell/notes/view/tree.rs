use super::{Rect, SplitAxis, TabGroup};

#[derive(Clone, Default)]
pub(super) enum Tree {
    #[default]
    Leaf,
    Branch {
        axis: SplitAxis,
        ratio: u16,
        minimum: (u16, u16),
        children: Box<[Tree; 2]>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Divider {
    pub rect: Rect,
    pub content: Rect,
    pub axis: SplitAxis,
    // The first group after the divider identifies a unique branch.
    pub boundary: usize,
}

#[derive(Default)]
pub(super) struct Layout {
    pub bodies: Vec<Rect>,
    pub dividers: Vec<Divider>,
}

impl Tree {
    pub fn wrap(&mut self, axis: SplitAxis) {
        let minimum = Self::combined(axis, self.minimum(), Self::Leaf.minimum());
        *self = Self::Branch {
            axis,
            ratio: 50,
            minimum,
            children: Box::new([std::mem::take(self), Self::Leaf]),
        };
    }

    fn count(&self) -> usize {
        match self {
            Self::Leaf => 1,
            Self::Branch { children, .. } => children[0].count() + children[1].count(),
        }
    }

    pub fn resize(&mut self, boundary: usize, value: u16) {
        if let Self::Branch {
            children, ratio, ..
        } = self
        {
            let pivot = children[0].count();
            match boundary.cmp(&pivot) {
                std::cmp::Ordering::Equal => *ratio = value,
                std::cmp::Ordering::Less => children[0].resize(boundary, value),
                std::cmp::Ordering::Greater => children[1].resize(boundary - pivot, value),
            }
        }
    }

    // Group indices follow leaf order. Return the surviving neighbor's new index.
    pub fn prune(&mut self, group: TabGroup) -> TabGroup {
        let Self::Branch {
            axis,
            children,
            minimum,
            ..
        } = self
        else {
            return 0;
        };
        let pivot = children[0].count();
        let side = usize::from(group >= pivot);
        let offset = side * pivot;
        if matches!(children[side], Self::Leaf) {
            *self = std::mem::take(&mut children[1 - side]);
            return group.saturating_sub(side);
        }
        let neighbor = offset + children[side].prune(group - offset);
        *minimum = Self::combined(*axis, children[0].minimum(), children[1].minimum());
        neighbor
    }

    fn minimum(&self) -> (u16, u16) {
        match self {
            Self::Leaf => (10, 2),
            Self::Branch { minimum, .. } => *minimum,
        }
    }

    fn combined(axis: SplitAxis, (w, h): (u16, u16), (x, y): (u16, u16)) -> (u16, u16) {
        match axis {
            SplitAxis::Rows => (w.max(x), h.max(3).saturating_add(y).saturating_add(2)),
            SplitAxis::Columns => (w.saturating_add(x).saturating_add(1), h.max(y)),
        }
    }

    pub fn fits(&self, content: Rect) -> bool {
        let (w, h) = self.minimum();
        matches!(self, Self::Leaf) || (content.width >= w && content.height >= h)
    }

    pub fn layout(&self, content: Rect) -> Option<Layout> {
        if !self.fits(content) {
            return None;
        }
        let mut layout = Layout::default();
        self.place(content, &mut layout);
        Some(layout)
    }

    fn place(&self, content: Rect, layout: &mut Layout) {
        let Self::Branch {
            axis,
            ratio,
            children,
            ..
        } = self
        else {
            layout.bodies.push(content);
            return;
        };
        let (w, h) = children[0].minimum();
        let (x, y) = children[1].minimum();
        let size = |span: u16, min, max| {
            ((u32::from(span - 1) * u32::from(*ratio) / 100) as u16).clamp(min, max)
        };
        let (mut first, mut rect, mut last) = (content, content, content);
        match axis {
            SplitAxis::Rows => {
                first.height = size(content.height, h.max(3), content.height - y - 2);
                rect.y = first.bottom();
                rect.height = 1;
                // Each lower subtree has its own tab strip.
                last.y = rect.bottom() + 1;
                last.height = content.bottom() - last.y;
            }
            SplitAxis::Columns => {
                first.width = size(content.width, w, content.width - x - 1);
                rect.x = first.right();
                rect.width = 1;
                last.x = rect.right();
                last.width = content.right() - last.x;
            }
        }
        children[0].place(first, layout);
        layout.dividers.push(Divider {
            rect,
            content,
            axis: *axis,
            boundary: layout.bodies.len(),
        });
        children[1].place(last, layout);
    }
}
