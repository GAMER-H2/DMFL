//! Shared text. Typing shows at once and is reconciled later: each edit is transformed over those that reached the
//! server first, so several people can type into the same text and all end up with the same result.

use serde::{Deserialize, Serialize};

/// Steps through a text from its start. Lengths are in bytes, on character boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Keep(u32),
    Insert(String),
    Delete(u32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit(pub Vec<Step>);

impl Edit {
    pub fn replace(len: usize, at: usize, del: usize, ins: &str) -> Self {
        let mut e = Edit::default();
        e.keep(at as u32);
        e.insert(ins);
        e.delete(del as u32);
        e.keep((len - at - del) as u32);
        e
    }

    fn keep(&mut self, n: u32) {
        match self.0.last_mut() {
            _ if n == 0 => {}
            Some(Step::Keep(k)) => *k += n,
            _ => self.0.push(Step::Keep(n)),
        }
    }

    fn delete(&mut self, n: u32) {
        match self.0.last_mut() {
            _ if n == 0 => {}
            Some(Step::Delete(k)) => *k += n,
            _ => self.0.push(Step::Delete(n)),
        }
    }

    /// Always before a deletion at the same place, so equal edits look equal.
    fn insert(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let n = self.0.len();
        match &mut self.0[..] {
            [.., Step::Insert(t)] | [.., Step::Insert(t), Step::Delete(_)] => t.push_str(s),
            [.., Step::Delete(_)] => self.0.insert(n - 1, Step::Insert(s.into())),
            _ => self.0.push(Step::Insert(s.into())),
        }
    }

    pub fn is_noop(&self) -> bool {
        self.0.iter().all(|s| matches!(s, Step::Keep(_)))
    }

    /// The changed text, or `None` if the edit doesn't fit it.
    pub fn apply(&self, text: &str) -> Option<String> {
        let mut out = String::with_capacity(text.len() + 16);
        let mut at = 0usize;
        for s in &self.0 {
            match s {
                Step::Keep(n) => {
                    let end = at.checked_add(*n as usize)?;
                    out.push_str(text.get(at..end)?);
                    at = end;
                }
                Step::Insert(t) => out.push_str(t),
                Step::Delete(n) => {
                    let end = at.checked_add(*n as usize)?;
                    text.get(at..end)?;
                    at = end;
                }
            }
        }
        (at == text.len()).then_some(out)
    }

    /// Where a caret ends up.
    pub fn shift(&self, caret: usize) -> usize {
        let (mut old, mut new) = (0usize, 0usize);
        for s in &self.0 {
            match s {
                Step::Keep(n) => {
                    if caret < old + *n as usize {
                        return new + (caret - old);
                    }
                    old += *n as usize;
                    new += *n as usize;
                }
                Step::Insert(t) if old < caret => new += t.len(),
                Step::Insert(_) => return new,
                Step::Delete(n) => {
                    if caret < old + *n as usize {
                        return new;
                    }
                    old += *n as usize;
                }
            }
        }
        new
    }

    /// One edit that does `self`, then `next`.
    pub fn then(&self, next: &Edit) -> Option<Edit> {
        let (mut a, mut b) = (Steps::new(self), Steps::new(next));
        let mut out = Edit::default();
        loop {
            match (a.head(), b.head()) {
                (None, None) => return Some(out),
                (Some(Step::Delete(n)), _) => {
                    out.delete(n);
                    a.skip();
                }
                (_, Some(Step::Insert(s))) => {
                    out.insert(&s);
                    b.skip();
                }
                (None, _) | (_, None) => return None,
                (Some(x), Some(y)) => {
                    let n = len(&x).min(len(&y));
                    match (x, y) {
                        (Step::Keep(_), Step::Keep(_)) => out.keep(n),
                        (Step::Keep(_), Step::Delete(_)) => out.delete(n),
                        (Step::Insert(s), Step::Keep(_)) => out.insert(s.get(..n as usize)?),
                        (Step::Insert(_), Step::Delete(_)) => {}
                        _ => return None,
                    }
                    a.take(n)?;
                    b.take(n)?;
                }
            }
        }
    }

    /// For two edits of the same text: `a` as it applies after `b`, and `b` as it applies after `a`. Where both insert
    /// at the same place, `a`'s text comes first.
    pub fn transform(a: &Edit, b: &Edit) -> Option<(Edit, Edit)> {
        let (mut x, mut y) = (Steps::new(a), Steps::new(b));
        let (mut a2, mut b2) = (Edit::default(), Edit::default());
        loop {
            match (x.head(), y.head()) {
                (None, None) => return Some((a2, b2)),
                (Some(Step::Insert(s)), _) => {
                    a2.insert(&s);
                    b2.keep(s.len() as u32);
                    x.skip();
                }
                (_, Some(Step::Insert(s))) => {
                    a2.keep(s.len() as u32);
                    b2.insert(&s);
                    y.skip();
                }
                (None, _) | (_, None) => return None,
                (Some(p), Some(q)) => {
                    let n = len(&p).min(len(&q));
                    match (p, q) {
                        (Step::Keep(_), Step::Keep(_)) => {
                            a2.keep(n);
                            b2.keep(n);
                        }
                        (Step::Delete(_), Step::Keep(_)) => a2.delete(n),
                        (Step::Keep(_), Step::Delete(_)) => b2.delete(n),
                        _ => {}
                    }
                    x.take(n)?;
                    y.take(n)?;
                }
            }
        }
    }
}

fn len(s: &Step) -> u32 {
    match s {
        Step::Keep(n) | Step::Delete(n) => *n,
        Step::Insert(s) => s.len() as u32,
    }
}

/// Walks through steps, taking parts of them.
struct Steps<'a> {
    list: &'a [Step],
    i: usize,
    off: u32,
}

impl<'a> Steps<'a> {
    fn new(e: &'a Edit) -> Self {
        Self { list: &e.0, i: 0, off: 0 }
    }

    fn head(&self) -> Option<Step> {
        Some(match self.list.get(self.i)? {
            Step::Keep(n) => Step::Keep(n - self.off),
            Step::Delete(n) => Step::Delete(n - self.off),
            Step::Insert(s) => Step::Insert(s.get(self.off as usize..).unwrap_or_default().into()),
        })
    }

    fn skip(&mut self) {
        self.i += 1;
        self.off = 0;
    }

    fn take(&mut self, n: u32) -> Option<()> {
        self.off += n;
        if self.off == len(self.list.get(self.i)?) {
            self.skip();
        }
        Some(())
    }
}

/// The server's copy.
#[derive(Clone, Debug, Default)]
pub struct Master {
    pub text: String,
    pub rev: u64,
    /// The latest edits, oldest first. The last one made `rev`.
    recent: std::collections::VecDeque<Edit>,
}

const HISTORY: usize = 1000;

impl Master {
    pub fn new(text: String) -> Self {
        Self { text, ..Default::default() }
    }

    /// Starts at a later revision, for a text that takes the place of another.
    pub fn at(text: String, rev: u64) -> Self {
        Self { text, rev, ..Default::default() }
    }

    /// Takes an edit of revision `base`, and returns it as it applies now. `None` if it can't be placed any more.
    pub fn edit(&mut self, base: u64, mut e: Edit) -> Option<Edit> {
        let behind = self.rev.checked_sub(base)? as usize;
        if behind > self.recent.len() {
            return None;
        }
        for done in self.recent.iter().skip(self.recent.len() - behind) {
            e = Edit::transform(done, &e)?.1;
        }
        self.text = e.apply(&self.text)?;
        self.rev += 1;
        self.recent.push_back(e.clone());
        if self.recent.len() > HISTORY {
            self.recent.pop_front();
        }
        Some(e)
    }
}

/// A client's copy, which may be ahead of the server's.
#[derive(Clone, Debug, Default)]
pub struct Replica {
    pub text: String,
    pub rev: u64,
    /// On its way to the server.
    sent: Option<Edit>,
    /// Made since.
    waiting: Option<Edit>,
}

impl Replica {
    pub fn new(text: String, rev: u64) -> Self {
        Self { text, rev, ..Default::default() }
    }

    pub fn pending(&self) -> bool {
        self.sent.is_some()
    }

    /// The user typed. Returns what to send now, if anything.
    pub fn local(&mut self, e: Edit) -> Option<(u64, Edit)> {
        self.text = e.apply(&self.text)?;
        if self.sent.is_none() {
            self.sent = Some(e.clone());
            return Some((self.rev, e));
        }
        self.waiting = match self.waiting.take() {
            Some(w) => w.then(&e),
            None => Some(e),
        };
        None
    }

    /// The server confirmed our edit. Returns the next one to send.
    pub fn ack(&mut self, rev: u64) -> Option<(u64, Edit)> {
        self.rev = rev;
        self.sent = self.waiting.take();
        self.sent.clone().map(|e| (self.rev, e))
    }

    /// Someone else's edit. Returns it as it applies to the text on this screen, to move carets with.
    pub fn remote(&mut self, rev: u64, e: Edit) -> Option<Edit> {
        let mut e = e;
        if let Some(s) = &self.sent {
            let (e2, s2) = Edit::transform(&e, s)?;
            (e, self.sent) = (e2, Some(s2));
        }
        if let Some(w) = &self.waiting {
            let (e2, w2) = Edit::transform(&e, w)?;
            (e, self.waiting) = (e2, Some(w2));
        }
        self.text = e.apply(&self.text)?;
        self.rev = rev;
        Some(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % n.max(1)
        }
    }

    fn random_edit(r: &mut Rng, text: &str) -> Edit {
        let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        let a = r.below(cuts.len());
        let b = (a + r.below(4)).min(cuts.len() - 1);
        let ins = ["", "x", "né", "🙂", "word "][r.below(5)];
        Edit::replace(text.len(), cuts[a], cuts[b] - cuts[a], ins)
    }

    #[test]
    fn transform_and_compose_agree() {
        let mut r = Rng(1);
        for _ in 0..5000 {
            let mut text = "añb🙂c".repeat(r.below(3));
            let (mut a, b) = (random_edit(&mut r, &text), random_edit(&mut r, &text));
            let mid = a.apply(&text).unwrap();
            let c = random_edit(&mut r, &mid);
            let both = a.then(&c).unwrap();
            assert_eq!(both.apply(&text), c.apply(&mid));
            a = both;
            let (a2, b2) = Edit::transform(&a, &b).unwrap();
            assert_eq!(b2.apply(&a.apply(&text).unwrap()), a2.apply(&b.apply(&text).unwrap()));
            text.clear();
        }
    }

    /// Three people type at once, with messages delayed at random.
    #[test]
    fn everyone_ends_up_with_the_same_text() {
        for seed in 0..200 {
            let mut r = Rng(seed);
            let start = "The quick brown fox".to_string();
            let mut master = Master::new(start.clone());
            let mut reps: Vec<Replica> = (0..3).map(|_| Replica::new(start.clone(), 0)).collect();
            let mut up: Vec<std::collections::VecDeque<(u64, Edit)>> = vec![Default::default(); 3];
            let mut down: Vec<std::collections::VecDeque<(u64, Edit, usize)>> = vec![Default::default(); 3];
            let mut typed = 0;
            while typed < 60 || up.iter().any(|q| !q.is_empty()) || down.iter().any(|q| !q.is_empty()) {
                let i = r.below(3);
                match r.below(3) {
                    0 if typed < 60 => {
                        typed += 1;
                        let e = random_edit(&mut r, &reps[i].text);
                        up[i].extend(reps[i].local(e));
                    }
                    1 => {
                        if let Some((base, e)) = up[i].pop_front() {
                            let e = master.edit(base, e).unwrap();
                            down.iter_mut().for_each(|q| q.push_back((master.rev, e.clone(), i)));
                        }
                    }
                    _ => {
                        if let Some((rev, e, by)) = down[i].pop_front() {
                            if by == i {
                                up[i].extend(reps[i].ack(rev));
                            } else {
                                reps[i].remote(rev, e).unwrap();
                            }
                        }
                    }
                }
            }
            for x in &reps {
                assert_eq!(x.text, master.text, "seed {seed}");
                assert!(!x.pending());
            }
        }
    }

    #[test]
    fn hostile_edits_are_refused() {
        let mut m = Master::new("né".into());
        assert!(m.edit(0, Edit(vec![Step::Keep(2), Step::Insert("x".into()), Step::Keep(1)])).is_none());
        assert!(m.edit(0, Edit(vec![Step::Keep(99)])).is_none());
        assert!(m.edit(5, Edit::default()).is_none());
        assert!(m.edit(0, Edit(vec![Step::Keep(u32::MAX), Step::Keep(u32::MAX)])).is_none());
        assert_eq!(m.text, "né");
    }

    #[test]
    fn carets_move_with_the_text() {
        let e = Edit::replace(10, 2, 3, "ab");
        assert_eq!([0, 2, 3, 5, 10].map(|c| e.shift(c)), [0, 2, 4, 4, 9]);
    }
}
