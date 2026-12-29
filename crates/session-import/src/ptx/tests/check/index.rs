//! The table that says where every block starts, followed number by number.
use super::source::{Span, blocks};

struct Reader<'a>(&'a [u8], usize);
impl Reader<'_> {
    fn next(&mut self, size: usize) -> Result<usize, String> {
        let bytes = self.0.get(self.1..self.1 + size).ok_or("index cut short")?;
        self.1 += size;
        Ok(bytes.iter().rev().fold(0, |n, &b| n << 8 | usize::from(b)))
    }
}
/// The block that starts here, if one of this kind does.
fn at(d: &[u8], start: usize, kind: usize) -> Result<Span, String> {
    let wrong = || format!("no block {kind:04x} at {start}");
    let head = d.get(start..start + 9).ok_or_else(wrong)?;
    let size = Reader(head, 3).next(4)?;
    if head[0] != 0x5a || head[2] != 0 || Reader(head, 7).next(2)? != kind {
        return Err(wrong());
    }
    Ok((start + 9, start + 7 + size))
}

/// Whether blocks of these kinds lie around the one that starts here.
fn leads(d: &[u8], kinds: &[u16], start: usize) -> bool {
    let mut inside = (20, d.len());
    kinds.iter().all(|kind| {
        let all = blocks(d, inside).into_iter();
        let mut own = all.filter(|b| (b.1.0 - 9..b.1.1).contains(&start));
        own.next().is_some_and(|b| {
            inside = b.1;
            b.0 == *kind
        })
    }) && inside.0 - 9 == start
}
/// Where a list has its rows, and where the blocks of their kind ahead of them
/// are. Only the document says so, never the index.
fn rows(d: &[u8], kind: usize, own: Span) -> Result<(Vec<usize>, Vec<usize>), String> {
    let inside = blocks(d, own);
    let wanted = match kind {
        0x1015 => Some(0x1014),
        0x1054 => Some(0x1052),
        0x2519 => Some(0x251a),
        _ => None,
    };
    let of = |b: &&(u16, Span)| wanted.is_none_or(|w| b.0 == w);
    let found = inside.iter().filter(of).count();
    // All tracks are in there twice. The second time counts.
    let ahead = if kind == 0x2519 { found / 2 } else { 0 };
    let odd = Err(format!(
        "the rows of {kind:04x} are not where they should be"
    ));
    let uneven = kind == 0x2519 && found % 2 != 0;
    if uneven || inside[..found].iter().any(|b| !of(&b)) {
        return odd;
    }
    let starts = |b: &[(u16, Span)]| b.iter().map(|b| b.1.0 - 9).collect::<Vec<_>>();
    let sets = (starts(&inside[..ahead]), starts(&inside[ahead..found]));
    if kind == 0x2519 && found == 0 {
        return Ok(sets);
    }
    let said = ahead.checked_sub(1).map_or(own.0, |n| inside[n].1.1);
    let mut next = said + 4;
    for row in &inside[ahead..found] {
        if row.1.0 - 9 != next {
            return odd;
        }
        next = row.1.1;
    }
    match Reader(d, said).next(4)? == found - ahead {
        true => Ok(sets),
        false => odd,
    }
}
/// Follows the pointer, and every number in the table to a block of the right
/// kind inside the right one. All tables have to be listed, and all rows of a
/// list. Returns how many numbers there were.
pub fn follow(d: &[u8]) -> Result<usize, String> {
    let table = Reader(d, 27).next(4)?;
    let (from, to) = at(d, table, 2)?;
    if to != d.len() {
        return Err("something follows the index".into());
    }
    let top = blocks(d, (20, d.len()));
    let mut left = top[1..top.len() - 1]
        .iter()
        .map(|b| b.1.0 - 9)
        .collect::<Vec<_>>();
    let mut r = Reader(&d[..to], from);
    let mut count = 0;
    // Lists, and all levels with the block that follows them.
    let (mut lists, mut picked) = (Vec::new(), Vec::new());
    for _ in 0..r.next(4)? {
        let levels = r.next(4)?;
        let mut around = (20, table);
        let mut kinds = Vec::new();
        let (mut kind, mut list) = (0, false);
        let (mut picks, mut starts) = (Vec::new(), Vec::new());
        for level in 0..levels {
            let inner = r.next(2)?;
            let start = r.next(4)?;
            if level == 0 {
                if start != 0xffff_ffff {
                    return Err("a first level has a start".into());
                }
            } else {
                let own = at(d, start, kind)?;
                if own.0 - 9 < around.0 || own.1 > around.1 {
                    return Err(format!("{kind:04x} at {start} is in another block"));
                }
                starts.push(start);
                (around, count) = (own, count + 1);
            }
            kind = inner;
            kinds.push(inner as u16);
            let (flag, number) = (r.next(1)?, r.next(4)?);
            // The last level is about no other block.
            if flag > 1 || number > 0 && (flag == 0 || level + 1 == levels) {
                return Err(format!("{kind:04x} has a wrong row {number}"));
            }
            let flag = flag == 1;
            picks.push((inner, flag, number));
            list = flag;
        }
        let items = r.next(4)?;
        let mut in_list = Vec::new();
        for item in 0..items {
            r.next(3)?;
            let several = r.next(2)?;
            for place in 1..=several {
                let start = r.next(4)?;
                count += 1;
                if list && item > 0 {
                    // Rows follow each other in the list, whatever they are.
                    if in_list.get(item - 1) != Some(&start) {
                        return Err(format!("row {item} of {kind:04x} is not at {start}"));
                    }
                    continue;
                }
                if item + 1 == items && place == several || list {
                    starts.push(start);
                }
                let own = at(d, start, kind)?;
                // Only the last is in the block that was named. Others can be in
                // one ahead of it.
                let named = own.0 - 9 >= around.0 && own.1 <= around.1;
                if !named && (place == several || !leads(d, &kinds, start)) {
                    return Err(format!("{kind:04x} at {start} is in another block"));
                }
                if levels == 1 {
                    let place = left.iter().position(|l| *l == start);
                    left.remove(place.ok_or(format!("{kind:04x} is no table"))?);
                }
                if !list {
                    continue;
                }
                lists.push(start);
                in_list = rows(d, kind, own)?.1;
                if in_list.len() != items - 1 {
                    return Err(format!("the index lacks rows of {kind:04x}"));
                }
            }
            r.next(6)?;
        }
        // Each block with the one inside it that the next level is about.
        let pairs = starts.windows(2).map(|w| (w[0], w[1]));
        picked.extend(picks.into_iter().zip(pairs));
    }
    for ((kind, flag, number), (own, inner)) in picked {
        let listed = lists.contains(&own);
        let right = if listed {
            let (ahead, rows) = rows(d, kind, at(d, own, kind)?)?;
            match rows.iter().position(|row| *row == inner) {
                Some(row) => flag && number == row + 1,
                None if ahead.contains(&inner) => !flag,
                None => flag && (number == 0 || number == rows.len()),
            }
        } else {
            !flag
        };
        if !right {
            return Err(format!("{inner} is not in row {number} of {kind:04x}"));
        }
    }
    if r.1 != to {
        return Err("the index has more than was read".into());
    }
    match left.first() {
        Some(start) => Err(format!("the table at {start} is not in the index")),
        None => Ok(count),
    }
}
