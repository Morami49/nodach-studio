//! BQ-hub-wake-rows (552b a, 24 Dec): the record packed into a few large rows, so waking the hub reads a dozen rows
//! instead of every event.
//!
//! Cloudflare's free plan allows 5 million SQL rows read a day per account. The hub re-read its whole events table
//! (one row per event, about 5,400 on 24 Dec) each time the Durable Object woke, and a merge pass that came back every
//! minute woke it about 1,440 times a day: both hubs stopped answering by late afternoon (22 and 23 Dec).
//!
//! The events table stays the record (one row per event, never changed or deleted). A chunk holds a JSON array of the
//! events with seq in (previous chunk's upto, upto], copied once those events have settled. A wake reads the chunks
//! plus only the events after the last chunk; when that tail has grown to `MIN_TAIL` rows it is packed into new chunks.

/// Pack the tail once it holds this many events.
pub const MIN_TAIL: usize = 500;
/// The most bytes one chunk holds (a Durable Object SQLite value may be up to 2 MB).
pub const MAX_BYTES: usize = 1_500_000;

/// Pack rows `(seq, event json)`, in seq order, into chunks `(upto, json array)` of at most `max_bytes` each. Packing
/// stops at the first event too big to fit a chunk on its own: that event and everything after it stay in the tail,
/// read row by row as before, so nothing is ever left out.
pub fn pack(rows: &[(i64, String)], max_bytes: usize) -> Vec<(i64, String)> {
    let mut out = vec![];
    let (mut buf, mut upto) = (String::new(), None::<i64>);
    for (seq, json) in rows {
        if json.len() + 2 > max_bytes { break; }
        if !buf.is_empty() && buf.len() + json.len() + 2 > max_bytes {
            buf.push(']');
            out.push((upto.unwrap(), std::mem::take(&mut buf)));
        }
        buf.push(if buf.is_empty() { '[' } else { ',' });
        buf.push_str(json);
        upto = Some(*seq);
    }
    if !buf.is_empty() { buf.push(']'); out.push((upto.unwrap(), buf)); }
    out
}

/// Should the tail be packed now?
pub fn should_pack(tail_rows: usize) -> bool { tail_rows >= MIN_TAIL }

/// Chunks are trusted only if each one's upto is above the one before it; otherwise the hub reads the events table
/// in full (and rebuilds the chunks).
pub fn uptos_ok(uptos: &[i64]) -> bool { uptos.windows(2).all(|w| w[0] < w[1]) && uptos.iter().all(|u| *u > 0) }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn rows(n: usize, size: usize) -> Vec<(i64, String)> {
        (1..=n).map(|i| (i as i64 * 2, format!("{{\"i\":{i},\"pad\":\"{}\"}}", "x".repeat(size)))).collect()
    }

    #[test]
    fn hub_wake_rows_pack_keeps_every_event_in_order() {
        let r = rows(1200, 900);
        let ch = pack(&r, 100_000);
        assert!(ch.len() > 5 && ch.len() < 20, "about 100 events a chunk: {}", ch.len());
        let mut all = vec![];
        for (_, j) in &ch { assert!(j.len() <= 100_000); all.extend(serde_json::from_str::<Vec<Value>>(j).unwrap()); }
        assert_eq!(all.len(), 1200);
        assert!(all.iter().enumerate().all(|(k, v)| v["i"] == k + 1));
        assert_eq!(ch.last().unwrap().0, 2400, "the last chunk ends at the last seq");
        assert!(uptos_ok(&ch.iter().map(|c| c.0).collect::<Vec<_>>()));
    }

    #[test]
    fn hub_wake_rows_pack_stops_at_an_event_too_big_for_a_chunk() {
        let mut r = rows(10, 10);
        r[6].1 = format!("{{\"big\":\"{}\"}}", "y".repeat(500));
        let ch = pack(&r, 200);
        let n: usize = ch.iter().map(|(_, j)| serde_json::from_str::<Vec<Value>>(j).unwrap().len()).sum();
        assert_eq!(n, 6, "events 1-6 packed; the big one and those after it stay in the tail");
        assert_eq!(ch.last().unwrap().0, 12);
    }

    #[test]
    fn hub_wake_rows_pack_threshold_and_upto_checks() {
        assert!(!should_pack(MIN_TAIL - 1) && should_pack(MIN_TAIL));
        assert!(pack(&[], MAX_BYTES).is_empty());
        assert!(uptos_ok(&[]) && uptos_ok(&[3, 9]) && !uptos_ok(&[9, 3]) && !uptos_ok(&[0]));
    }
}
