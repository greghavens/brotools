//! Reads Turtle, the language in which LV2 plug-ins are described, as far as these files
//! use it. They are those of others, so everything in here has a limit.
use super::Result;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The most statements of all files together, bytes that are kept of them, characters of
/// one name, and brackets in brackets.
const MOST: usize = 400_000;
const BYTES: usize = 64 << 20;
const LONG: usize = 4096;
const DEEP: usize = 32;
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Literal {
    Plain,
    Language,
    Bare,
    Typed(Arc<str>),
    /// A local atom:Path uses the directory of its declaring document.
    LocalPath(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Term {
    /// An address. One that begins nowhere belongs to the folder of the file.
    Name(Arc<str>),
    /// Something without a name, by a number that no other file has.
    Blank(usize),
    /// The original spelling of a number, or text with its optional type.
    Text(Arc<str>, Literal),
}
/// All that some files say, by what they say it of.
#[derive(Debug, Default)]
pub struct Facts {
    /// A forwarding sheet must use its own directory for relative links.
    pub(super) explicit_base: bool,
    all: HashMap<Term, Vec<(Arc<str>, Term)>>,
    /// What is of a kind, in the order of the files.
    kinds: Vec<(Term, Arc<str>)>,
    /// Each address once, as most come up again and again.
    known: HashSet<Arc<str>>,
    count: usize,
    bytes: usize,
    blanks: usize,
}
impl Facts {
    pub fn properties(&self, of: &Term) -> &[(Arc<str>, Term)] {
        self.all.get(of).map_or(&[][..], |all| all)
    }
    pub fn of<'a>(&'a self, of: &Term, what: &'a str) -> impl Iterator<Item = &'a Term> + use<'a> {
        let own = self.properties(of);
        own.iter().filter(move |f| *f.0 == *what).map(|f| &f.1)
    }
    pub fn is_a(&self, of: &Term, kind: &str) -> bool {
        self.of(of, TYPE)
            .any(|t| matches!(t, Term::Name(n) if **n == *kind))
    }
    /// Everything of this kind.
    pub fn all_of(&self, kind: &str) -> Vec<Term> {
        let mut seen = HashSet::new();
        let own = self
            .kinds
            .iter()
            .filter(|k| *k.1 == *kind && seen.insert(&k.0));
        own.map(|k| k.0.clone()).collect()
    }
    /// Text of this kind, rather one that is in no language.
    pub fn text(&self, of: &Term, what: &str) -> Option<String> {
        let all = self.of(of, what).filter_map(|t| match t {
            Term::Text(text, kind) => Some((matches!(kind, Literal::Language), text)),
            _ => None,
        });
        all.min_by_key(|t| t.0).map(|t| t.1.to_string())
    }
    fn grow(&mut self, bytes: usize) -> Result<()> {
        self.bytes += bytes;
        match self.bytes <= BYTES {
            true => Ok(()),
            false => Err("it says too much".into()),
        }
    }
    fn name(&mut self, name: &str) -> Result<Arc<str>> {
        if let Some(own) = self.known.get(name) {
            return Ok(own.clone());
        }
        self.grow(name.len())?;
        let own = Arc::<str>::from(name);
        self.known.insert(own.clone());
        Ok(own)
    }
    /// Takes up the text of a file of this name, which it can mean without naming it.
    pub fn read(&mut self, file: &str, text: &str) -> Result<()> {
        let mut own = Reader {
            text,
            file,
            at: 0,
            base: String::new(),
            short: HashMap::new(),
            names: HashMap::new(),
            facts: self,
        };
        let read = own.file();
        let at = own.at;
        let line = || {
            text.as_bytes()[..at]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1
        };
        read.map_err(|e| format!("line {}: {e}", line()).into())
    }
}
struct Reader<'a> {
    text: &'a str,
    file: &'a str,
    at: usize,
    base: String,
    short: HashMap<String, String>,
    names: HashMap<String, usize>,
    facts: &'a mut Facts,
}
impl<'a> Reader<'a> {
    /// What is left, behind spaces and notes.
    fn rest(&mut self) -> &'a str {
        loop {
            let rest = &self.text[self.at..];
            let own = rest.trim_start();
            self.at += rest.len() - own.len();
            if !own.starts_with('#') {
                return own;
            }
            self.at += own.find('\n').unwrap_or(own.len());
        }
    }
    fn takes(&mut self, what: &str) -> bool {
        let there = self.rest().starts_with(what);
        if there {
            self.at += what.len();
        }
        there
    }
    fn wants(&mut self, what: &str) -> Result<()> {
        match self.takes(what) {
            true => Ok(()),
            false => Err(format!("{what} is missing").into()),
        }
    }
    /// As many characters as fit, from right here.
    fn run(&mut self, fits: impl Fn(char) -> bool) -> &'a str {
        let rest = &self.text[self.at..];
        let own = &rest[..rest.find(|c| !fits(c)).unwrap_or(rest.len())];
        self.at += own.len();
        own
    }
    /// This word, with a space or an address behind it.
    fn word(&mut self, word: &str) -> bool {
        let rest = self.rest();
        let own = rest.get(..word.len());
        let there = own.is_some_and(|w| w.eq_ignore_ascii_case(word))
            && rest[word.len()..].starts_with(|c: char| c.is_whitespace() || c == '<');
        if there {
            self.at += word.len();
        }
        there
    }
    fn file(&mut self) -> Result<()> {
        while !self.rest().is_empty() {
            let old = self.rest().starts_with('@');
            if self.word("@prefix") || self.word("prefix") {
                self.rest();
                let name = self.run(|c| c != ':' && !c.is_whitespace());
                self.wants(":")?;
                let full = self.address()?;
                self.short.insert(name.into(), full);
            } else if self.word("@base") || self.word("base") {
                self.facts.explicit_base = true;
                self.base = self.address()?;
            } else {
                let of = self.term(0)?;
                self.list(&of, 0)?;
                self.wants(".")?;
                continue;
            }
            if old {
                self.wants(".")?;
            }
        }
        Ok(())
    }
    /// What is said of one thing, up to the end of that.
    fn list(&mut self, of: &Term, deep: usize) -> Result<()> {
        while !self.rest().starts_with(['.', ']']) {
            let what = match self.word("a") {
                true => self.facts.name(TYPE)?,
                false => match self.term(deep)? {
                    Term::Name(name) => name,
                    _ => return Err("this cannot be said of anything".into()),
                },
            };
            loop {
                let is = self.term(deep)?;
                let facts = &mut *self.facts;
                if facts.count >= MOST {
                    return Err("it says too much".into());
                }
                facts.count += 1;
                if let (TYPE, Term::Name(kind)) = (&*what, &is) {
                    facts.kinds.push((of.clone(), kind.clone()));
                }
                let own = facts.all.entry(of.clone()).or_default();
                own.push((what.clone(), is));
                if !self.takes(",") {
                    break;
                }
            }
            if !self.takes(";") {
                return Ok(());
            }
            while self.takes(";") {}
        }
        Ok(())
    }
    fn blank(&mut self) -> usize {
        self.facts.blanks += 1;
        self.facts.blanks
    }
    fn term(&mut self, deep: usize) -> Result<Term> {
        if deep > DEEP {
            return Err("there are too many brackets in brackets".into());
        }
        let rest = self.rest();
        if rest.starts_with('<') {
            let own = self.address()?;
            return Ok(Term::Name(self.facts.name(&own)?));
        }
        if self.takes("[") {
            let own = Term::Blank(self.blank());
            self.list(&own, deep + 1)?;
            self.wants("]")?;
            return Ok(own);
        }
        if self.takes("(") {
            // Nothing that matters here is in a list.
            while !self.takes(")") {
                self.term(deep + 1)?;
            }
            return Ok(Term::Blank(self.blank()));
        }
        if rest.starts_with(['"', '\'']) {
            return self.string();
        }
        if self.takes("_:") {
            let name = self.name()?;
            let own = match self.names.get(&name) {
                Some(n) => *n,
                None => self.blank(),
            };
            self.names.insert(name, own);
            return Ok(Term::Blank(own));
        }
        if rest.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) {
            let own = self.run(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
            // A dot behind it ends the statement.
            let number = own.trim_end_matches('.');
            self.at -= own.len() - number.len();
            return match number.parse::<f64>() {
                Ok(_) => self.text(number, Literal::Bare),
                Err(_) => Err("a number makes no sense".into()),
            };
        }
        let name = self.name()?;
        if name == "true" || name == "false" {
            return self.text(&name, Literal::Bare);
        }
        let full = self.full(&name)?;
        Ok(Term::Name(self.facts.name(&full)?))
    }
    /// The address that a short name stands for.
    fn full(&self, name: &str) -> Result<String> {
        let (short, own) = name.split_once(':').ok_or("a name makes no sense")?;
        let full = self.short.get(short);
        let full = full.ok_or_else(|| format!("nobody says what {short}: is"))?;
        Ok(format!("{full}{own}"))
    }
    /// A short name, with what is written behind backslashes in it.
    fn name(&mut self) -> Result<String> {
        let from = self.at;
        let mut own = String::new();
        loop {
            let fits = |c: char| c.is_alphanumeric() || "_:-.%".contains(c);
            own += self.run(fits);
            if !self.text[self.at..].starts_with('\\') {
                break;
            }
            self.at += 1;
            let next = self.text[self.at..].chars().next();
            let next = next.ok_or("the file is cut short")?;
            self.at += next.len_utf8();
            own.push(next);
            if own.len() > LONG {
                break;
            }
        }
        // A dot behind it ends the statement.
        let name = own.trim_end_matches('.');
        self.at -= own.len() - name.len();
        match name.is_empty() || self.at - from > LONG {
            true => Err("a name makes no sense".into()),
            false => Ok(name.into()),
        }
    }
    fn address(&mut self) -> Result<String> {
        self.wants("<")?;
        let own = self.run(|c| c != '>' && c != '\n');
        self.wants(">")?;
        if own.len() + self.base.len().max(self.file.len()) > LONG {
            return Err("an address is too long".into());
        }
        Ok(match own.contains(':') {
            true => own.into(),
            false if self.base.is_empty() && (own.is_empty() || own.starts_with('#')) => {
                format!("{}{own}", self.file)
            }
            false => format!("{}{own}", self.base),
        })
    }
    fn text(&mut self, own: &str, kind: Literal) -> Result<Term> {
        self.facts.grow(own.len())?;
        Ok(Term::Text(own.into(), kind))
    }
    fn string(&mut self) -> Result<Term> {
        let rest = self.rest();
        let one = &rest[..1];
        let three = one.repeat(3);
        let (end, long) = match rest.starts_with(&three) {
            true => (&*three, true),
            false => (one, false),
        };
        self.at += end.len();
        let mut all = String::new();
        loop {
            let rest = &self.text[self.at..];
            if rest.starts_with(end) {
                self.at += end.len();
                break;
            }
            let next = rest.chars().next().ok_or("a text has no end")?;
            self.at += next.len_utf8();
            if next == '\n' && !long {
                return Err("a text has no end".into());
            }
            if next != '\\' {
                all.push(next);
                continue;
            }
            let kind = self.text[self.at..].chars().next();
            let kind = kind.ok_or("a text has no end")?;
            self.at += kind.len_utf8();
            let digits = match kind {
                'u' => 4,
                'U' => 8,
                _ => {
                    all.push(match kind {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                    continue;
                }
            };
            let number = self.text[self.at..].get(..digits);
            let number = number.and_then(|n| u32::from_str_radix(n, 16).ok());
            let sign = number.and_then(char::from_u32);
            all.push(sign.ok_or("a text makes no sense")?);
            self.at += digits;
        }
        let kind = if self.text[self.at..].starts_with('@') {
            self.at += 1;
            self.run(|c| c.is_ascii_alphanumeric() || c == '-');
            Literal::Language
        } else if self.text[self.at..].starts_with("^^") {
            self.at += 2;
            let uri = match self.text[self.at..].starts_with('<') {
                true => self.address()?,
                false => {
                    let name = self.name()?;
                    self.full(&name)?
                }
            };
            if uri == "http://lv2plug.in/ns/ext/atom#Path" && self.base.is_empty() {
                Literal::LocalPath(self.facts.name(self.file)?)
            } else {
                Literal::Typed(self.facts.name(&uri)?)
            }
        } else {
            Literal::Plain
        };
        self.text(&all, kind)
    }
}
