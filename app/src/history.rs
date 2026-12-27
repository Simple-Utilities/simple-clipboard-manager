//! The clipboard history itself. No Win32 calls, so it can be unit-tested.

pub const MAX_ITEMS: usize = 50;
pub const MAX_BYTES: usize = 200 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// `html` and `rtf` hold the same text with formatting, as the source app wrote it.
    /// They are empty if it had none.
    Text { text: String, html: Vec<u8>, rtf: Vec<u8> },
    /// `dib` is a packed device-independent bitmap, as in `CF_DIB`. `png` keeps
    /// transparency; it is empty if the source app did not provide it.
    Image { width: u32, height: u32, dib: Vec<u8>, png: Vec<u8> },
}

impl Content {
    pub fn size(&self) -> usize {
        match self {
            Content::Text { text, html, rtf } => text.len() + html.len() + rtf.len(),
            Content::Image { dib, png, .. } => dib.len() + png.len(),
        }
    }

    /// The same text or picture, whatever the formatting.
    fn same_as(&self, other: &Content) -> bool {
        match (self, other) {
            (Content::Text { text: a, .. }, Content::Text { text: b, .. }) => a == b,
            (Content::Image { dib: a, .. }, Content::Image { dib: b, .. }) => a == b,
            _ => false,
        }
    }

    fn has_extras(&self) -> bool {
        match self {
            Content::Text { html, rtf, .. } => !html.is_empty() || !rtf.is_empty(),
            Content::Image { png, .. } => !png.is_empty(),
        }
    }

    /// Short text for the list: the first non-blank lines, or the image size.
    pub fn preview(&self) -> String {
        match self {
            Content::Image { width, height, .. } => format!("Image {width} x {height}"),
            Content::Text { text: t, .. } => {
                let mut out = String::new();
                let lines = t.lines().map(str::trim).filter(|l| !l.is_empty());
                for line in lines.take(2) {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.extend(line.chars().take(200).map(|c| if c.is_control() { ' ' } else { c }));
                }
                if out.is_empty() {
                    out.push_str("(blank text)");
                }
                out
            }
        }
    }

    fn matches(&self, lower_query: &str) -> bool {
        match self {
            Content::Text { text, .. } => text.to_lowercase().contains(lower_query),
            Content::Image { .. } => self.preview().to_lowercase().contains(lower_query),
        }
    }
}

pub struct Item {
    pub id: u64,
    pub pinned: bool,
    pub content: Content,
}

/// Items are kept newest first. Ids start at 1 and are never reused.
#[derive(Default)]
pub struct History {
    items: Vec<Item>,
    last_id: u64,
}

impl History {
    pub fn with_pins(pins: Vec<Content>) -> Self {
        let mut h = History::default();
        for content in pins {
            h.last_id += 1;
            h.items.push(Item { id: h.last_id, pinned: true, content });
        }
        h
    }

    /// Adds content as the newest item. A repeat moves the existing item up instead and
    /// takes over the new formatting. A repeat without formatting keeps the old one, so
    /// pasting an item as plain text does not lose it. Returns true if a pin changed.
    pub fn add(&mut self, content: Content) -> bool {
        if content.size() > MAX_BYTES {
            return false;
        }
        if let Some(i) = self.items.iter().position(|it| it.content.same_as(&content)) {
            let update = content.has_extras() && self.items[i].content != content;
            if update {
                self.items[i].content = content;
            }
            if self.items[i].pinned {
                return update;
            }
            let item = self.items.remove(i);
            self.items.insert(0, item);
            self.trim();
            return false;
        }
        self.last_id += 1;
        self.items.insert(0, Item { id: self.last_id, pinned: false, content });
        self.trim();
        false
    }

    fn trim(&mut self) {
        let (mut count, mut bytes, mut full) = (0, 0, false);
        self.items.retain(|it| {
            if it.pinned {
                return true;
            }
            count += 1;
            bytes += it.content.size();
            // Once one item does not fit, everything older goes too.
            full |= count > MAX_ITEMS || bytes > MAX_BYTES;
            !full
        });
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|it| it.id == id)
    }

    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(i) = self.items.iter().position(|it| it.id == id) {
            let mut item = self.items.remove(i);
            item.pinned = !item.pinned;
            self.items.insert(0, item);
            self.trim();
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|it| it.id != id);
    }

    pub fn clear_unpinned(&mut self) {
        self.items.retain(|it| it.pinned);
    }

    pub fn pins(&self) -> impl Iterator<Item = &Content> {
        self.items.iter().filter(|it| it.pinned).map(|it| &it.content)
    }

    /// Items matching the search, pins first.
    pub fn search(&self, query: &str) -> Vec<&Item> {
        let q = query.trim().to_lowercase();
        let hit = |it: &&Item| q.is_empty() || it.content.matches(&q);
        let pinned = self.items.iter().filter(|it| it.pinned).filter(hit);
        let rest = self.items.iter().filter(|it| !it.pinned).filter(hit);
        pinned.chain(rest).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Content {
        formatted(s, "")
    }
    fn formatted(s: &str, html: &str) -> Content {
        Content::Text { text: s.into(), html: html.into(), rtf: Vec::new() }
    }
    fn shown(h: &History, q: &str) -> Vec<String> {
        h.search(q).iter().map(|i| i.content.preview()).collect()
    }
    fn image(bytes: usize, tag: u8) -> Content {
        Content::Image { width: 4, height: 3, dib: vec![tag; bytes], png: Vec::new() }
    }

    #[test]
    fn newest_first_without_duplicates() {
        let mut h = History::default();
        for s in ["a", "b", "c", "a"] {
            h.add(text(s));
        }
        assert_eq!(shown(&h, ""), ["a", "c", "b"]);
    }

    #[test]
    fn pins_come_first_and_survive_clear() {
        let mut h = History::default();
        for s in ["a", "b", "c"] {
            h.add(text(s));
        }
        let a = h.search("a")[0].id;
        h.toggle_pin(a);
        assert_eq!(shown(&h, ""), ["a", "c", "b"]);
        h.add(text("a"));
        assert!(h.get(a).unwrap().pinned);
        h.clear_unpinned();
        assert_eq!(shown(&h, ""), ["a"]);
        h.toggle_pin(a);
        h.clear_unpinned();
        assert!(shown(&h, "").is_empty());
    }

    #[test]
    fn count_limit_drops_oldest_but_not_pins() {
        let mut h = History::default();
        h.add(text("keep"));
        h.toggle_pin(1);
        for i in 0..MAX_ITEMS + 5 {
            h.add(text(&format!("n{i}")));
        }
        let all = shown(&h, "");
        assert_eq!(all.len(), MAX_ITEMS + 1);
        assert_eq!(all[0], "keep");
        assert_eq!(all[1], format!("n{}", MAX_ITEMS + 4));
        assert!(!all.contains(&"n4".to_string()) && all.contains(&"n5".to_string()));
    }

    #[test]
    fn size_limit_drops_oldest() {
        let mut h = History::default();
        h.add(text("old"));
        h.add(image(MAX_BYTES / 2, 1));
        h.add(image(MAX_BYTES / 2, 2));
        assert_eq!(h.search("").len(), 2);
        h.add(image(MAX_BYTES + 1, 3));
        assert_eq!(h.search("").len(), 2);
    }

    #[test]
    fn search_ignores_case_and_finds_images() {
        let mut h = History::default();
        h.add(text("Hello World"));
        h.add(text("नमस्ते दुनिया"));
        h.add(image(10, 0));
        assert_eq!(shown(&h, "WORLD"), ["Hello World"]);
        assert_eq!(shown(&h, "दुनिया"), ["नमस्ते दुनिया"]);
        assert_eq!(shown(&h, "image"), ["Image 4 x 3"]);
        assert!(shown(&h, "zzz").is_empty());
    }

    #[test]
    fn formatting_is_updated_but_not_lost() {
        let html = |h: &History| match &h.search("")[0].content {
            Content::Text { html, .. } => String::from_utf8(html.clone()).unwrap(),
            _ => unreachable!(),
        };
        let mut h = History::default();
        assert!(!h.add(formatted("a", "<b>")));
        assert!(!h.add(text("a")));
        assert_eq!((h.search("").len(), html(&h)), (1, "<b>".into()));
        h.toggle_pin(1);
        assert!(!h.add(formatted("a", "<b>")));
        assert!(h.add(formatted("a", "<i>")));
        assert_eq!((h.search("").len(), html(&h)), (1, "<i>".into()));
    }

    #[test]
    fn remove_and_preview() {
        let mut h = History::default();
        h.add(text("\r\n\n  one\tx\r\n\r\ntwo\nthree"));
        assert_eq!(shown(&h, ""), ["one x\ntwo"]);
        h.remove(1);
        assert!(h.get(1).is_none());
        assert_eq!(text(" \n ").preview(), "(blank text)");
    }
}
