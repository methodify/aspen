//! How bus messages look inside a user line. One write can hold several of
//! them and then the operator's own words, and a runtime can join several
//! writes into one line, so everything that reads a line splits it here.

/// Starts a bus message's header line.
pub const HEAD: &str = "[aspen bus]";

/// The end-of-message line: a bus message runs from its header to this.
pub const END: &str = "[aspen bus end]";

/// (is_bus, text) segments of a user line, in order. A bus segment runs
/// from its header line to [`END`] (older ones, without the end line, to the
/// end of the text); anything else is the operator's.
pub fn split_segments(text: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut cur = String::new();
    let mut in_bus = false;
    let flush = |out: &mut Vec<(bool, String)>, cur: &mut String, bus: bool| {
        let t = cur.trim().to_owned();
        if !t.is_empty() {
            out.push((bus, t));
        }
        cur.clear();
    };
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches(['\n', '\r']);
        if !in_bus && l.trim_start().starts_with(HEAD) {
            flush(&mut out, &mut cur, false);
            in_bus = true;
            cur.push_str(line);
        } else if in_bus && l.trim() == END {
            cur.push_str(line);
            flush(&mut out, &mut cur, true);
            in_bus = false;
        } else {
            cur.push_str(line);
        }
    }
    flush(&mut out, &mut cur, in_bus);
    out
}

/// The segment that stands for the whole line: it keeps the line's id and
/// its images. The operator's first words, or the first bus message in a
/// line that has nothing else.
pub fn main_segment(segs: &[(bool, String)]) -> usize {
    segs.iter().position(|(bus, _)| !bus).unwrap_or(0)
}

/// What the operator wrote in this line, or `None` when it is all from the
/// bus.
pub fn own_words(text: &str) -> Option<String> {
    split_segments(text)
        .into_iter()
        .find(|(bus, _)| !bus)
        .map(|(_, t)| t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operators_words_stand_for_the_line() {
        let note = "[aspen bus] ambient from @operator\njoined\n[aspen bus end]\n";
        let both = format!("{note}\nstart with the README\nthen stop");
        let segs = split_segments(&both);
        assert_eq!(segs.len(), 2);
        assert_eq!(main_segment(&segs), 1);
        assert_eq!(
            own_words(&both).as_deref(),
            Some("start with the README\nthen stop")
        );
        assert_eq!(own_words(note), None);
        assert_eq!(main_segment(&split_segments(note)), 0);
    }
}
