//! Immutable interval bounds in document order, compiled off the audio thread.
use super::Region;

const LEAF: usize = 8;

struct Node {
    start: u64,
    stop: u64,
    after: usize,
    first: usize,
    count: usize,
}

pub(super) struct Schedule(Vec<Node>);

impl Schedule {
    pub(super) fn compile(regions: &[Region]) -> Self {
        let mut tree = Self(Vec::new());
        if !regions.is_empty() {
            tree.append(regions, 0);
        }
        tree
    }

    // Preorder layout lets a render skip a complete subtree with one jump.
    fn append(&mut self, regions: &[Region], first: usize) -> (u64, u64) {
        let index = self.0.len();
        self.0.push(Node {
            start: 0,
            stop: 0,
            after: 0,
            first,
            count: regions.len(),
        });
        let (start, stop) = if regions.len() <= LEAF {
            regions
                .iter()
                .fold((u64::MAX, 0), |(a, b), r| (a.min(r.start), b.max(r.stop)))
        } else {
            let (left, right) = regions.split_at(regions.len() / 2);
            let (a, b) = self.append(left, first);
            let (c, d) = self.append(right, first + left.len());
            (a.min(c), b.max(d))
        };
        let after = self.0.len();
        let node = &mut self.0[index];
        node.start = start;
        node.stop = stop;
        node.after = after;
        (start, stop)
    }

    pub(super) fn candidates<'a>(
        &'a self,
        regions: &'a [Region],
        start: u64,
        stop: u64,
    ) -> impl Iterator<Item = &'a Region> {
        let mut index = 0;
        std::iter::from_fn(move || {
            while let Some(node) = self.0.get(index) {
                if node.stop <= start || node.start >= stop {
                    index = node.after;
                } else {
                    index += 1;
                    if node.count <= LEAF {
                        return Some(&regions[node.first..node.first + node.count]);
                    }
                }
            }
            None
        })
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn sparse_seek_visits_only_one_leaf() {
        let audio = crate::disk::Media::held(Arc::new(vec![[0.; 2]]));
        let regions: Vec<_> = (0..65536)
            .map(|i| Region {
                channel: None,
                source: crate::Source::Audio(audio.clone(), None),
                start: i * 1024,
                stop: i * 1024 + 1,
                offset: 0,
                track: 0,
                gain: 1.,
                fades: None,
                line: Default::default(),
            })
            .collect();
        let schedule = Schedule::compile(&regions);
        for index in [0, 177, 32768, 65535] {
            let pos = index * 1024;
            let candidates: Vec<_> = schedule.candidates(&regions, pos, pos + 64).collect();
            assert_eq!(candidates.len(), LEAF);
            assert!(candidates.iter().any(|r| r.start == pos));
        }
        assert_eq!(schedule.candidates(&regions, 7169, 8192).count(), 0);
    }
}
