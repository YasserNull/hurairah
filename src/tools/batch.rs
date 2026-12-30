// Work with much to go through (a file of 13,000 lines to translate, a long list): what is only read is gone when the chat
// is compacted. A real run read the same lists of words for an hour, was compacted eleven times, and wrote none of them.
// Counted here: what was read since something of the work was last written. Much read: told once to go in batches. The chat
// compacted with nothing written: only a few reads more run until something is written, or the answer given.

pub const MOST_AFTER_LOSS: usize = 6; // reads, once what was read before was lost
const FEW: usize = 4; // reads with nothing written before a compaction, from which on it was a loss
pub const MOST_TURNS: usize = 8; // turns the call limit cut that go on, while each of them wrote a batch
const LONG: usize = 1000; // characters of a command that may hold a batch of the work itself, and not only make lists

#[derive(Debug, Default)]
pub struct Batch {
    chars: usize,
    reads: usize,
    told: bool,
    lost: bool,
    wrote: bool, // in this turn, once told
    turns: usize,
}

impl Batch {
    // a call that wrote a file of the work
    pub fn wrote(&mut self) {
        (self.chars, self.reads, self.lost) = (0, 0, false);
        self.wrote = self.told;
    }

    // a call that only read; what it is told, if anything. `ctx`: the model's context, in tokens (a token is some four
    // characters: that many characters are a quarter of it)
    pub fn read(&mut self, chars: usize, ctx: usize) -> Option<String> {
        self.chars += chars;
        self.reads += 1;
        if self.told || self.reads < FEW || self.chars < ctx {
            return None;
        }
        self.told = true;
        Some(HOW.to_string())
    }

    pub fn compacted(&mut self) {
        if self.reads >= FEW {
            (self.lost, self.told) = (true, true);
        }
        (self.chars, self.reads) = (0, 0);
    }

    // is work in batches going on? (each of them is quick work, and thinks at low: at the user's xhigh a real run thought
    // for a minute before each)
    pub fn on(&self) -> bool {
        self.told
    }

    // does no other read run now?
    pub fn full(&self) -> bool {
        self.lost && self.reads >= MOST_AFTER_LOSS
    }

    // the call limit cut a turn: does the work go on in another, as it did before?
    pub fn goes_on(&mut self) -> bool {
        let go = std::mem::take(&mut self.wrote) && self.turns < MOST_TURNS;
        self.turns += go as usize;
        go
    }
}

// does this command write a part of the work? (A short one that saves a list for later only reads.)
pub fn writes(cmd: &str) -> bool {
    cmd.len() >= LONG && (super::command::writes_file(cmd) || ["write(", "dump("].iter().any(|w| cmd.contains(w)))
}

// is it a look at what is there, and no run of the program or build?
pub fn reads(cmd: &str) -> bool {
    !writes(cmd) && (!super::command::runs_or_builds(cmd) || super::command::inline_script(cmd))
}

const HOW: &str = "(hurairah: much was read and nothing is written yet. What is only read is lost when this chat is compacted. If the request is to make or change something from this, go in batches from now on: print at most 100 items that are not done yet, write the finished result of exactly these into the file with your next call (write with append true, or add to a list in it with edit; do not write the file anew), then print the next 100. Do not list, count or sort everything again, and do not plan it anew: each batch is quick work. When many items are the same, save the different ones to a file once, and go through that; a short script puts the results in their places at the end. If it is only a question, answer it as soon as you can.)";

pub fn full_note() -> String {
    format!("not run: the chat was compacted with nothing written, so what was read before is lost, and {} more reads have run since. Reading on would lose it again. Write now the finished result of the items you see above, also when they are only some of all (add them to the file: write with append true, or edit); after that, reading goes on with the next 100 items. If the request is only a question, answer it now.", MOST_AFTER_LOSS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn much_read_is_told_once_and_a_loss_stops_the_reading() {
        let mut b = Batch::default();
        assert!((0..3).all(|_| b.read(9000, 32000).is_none()));
        assert!(b.read(9000, 32000).unwrap().contains("at most 100 items") && b.read(9000, 32000).is_none() && !b.full());
        b.compacted();
        assert!(!b.full());
        (0..MOST_AFTER_LOSS).for_each(|_| assert!(b.read(10, 32000).is_none()));
        assert!(b.full());
        b.wrote();
        assert!(!b.full() && b.goes_on() && !b.goes_on());
        // written in time: a compaction loses nothing
        b.compacted();
        (0..20).for_each(|_| assert!(b.read(10, 32000).is_none()));
        assert!(!b.full());
    }

    #[test]
    fn small_work_is_told_nothing_and_goes_on_once() {
        let mut b = Batch::default();
        assert!((0..20).all(|_| b.read(500, 32000).is_none()));
        b.wrote();
        assert!(!b.goes_on());
        let mut b = Batch { told: true, ..Batch::default() };
        assert_eq!((0..20).filter(|_| { b.wrote(); b.goes_on() }).count(), MOST_TURNS);
    }

    #[test]
    fn a_script_that_prints_or_saves_a_list_reads() {
        assert!(reads("python3 -c \"import json; print(json.load(open('v0.json')))\"") && reads("cat a.lang | head -300"));
        assert!(reads("python3 - <<'EOF'\nimport json\njson.dump(sorted(w), open('v0.json','w'))\nEOF"));
        let batch = format!("python3 - <<'EOF'\nW = {{{}}}\nopen('g.py','a').write(repr(W))\nEOF", "'stone': 'حجر', ".repeat(60));
        assert!(writes(&batch) && !reads(&batch));
        assert!(!reads("cargo test") && !reads("python3 translate.py"));
    }
}
