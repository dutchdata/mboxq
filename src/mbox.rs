use memchr::memmem;

/// Yields (byte_offset, raw_message_bytes) for each mbox record.
pub fn iter_messages<'a>(bytes: &'a [u8]) -> impl Iterator<Item = (u64, &'a [u8])> + 'a {
    let finder = memmem::Finder::new(b"\nFrom ");
    let mut start: usize = 0;
    // mbox files start with "From " (no leading \n); handle that
    let first_ok = bytes.starts_with(b"From ");
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        if start == 0 && !first_ok {
            // skip to first "From "
            if let Some(p) = finder.find(bytes) {
                start = p + 1;
            } else {
                return None;
            }
        }
        let search_from = (start + 1).min(bytes.len());
        let end = finder
            .find(&bytes[search_from..])
            .map(|p| p + search_from)
            .unwrap_or(bytes.len());
        let raw = &bytes[start..end];
        let off = start as u64;
        start = if end == bytes.len() { end } else { end + 1 };
        Some((off, raw))
    })
}
