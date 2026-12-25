mod phone;

struct Board {
    labels: Vec<String>,
    selected: usize,
}

fn parse_labels(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|word| word.trim().to_ascii_lowercase())
        .filter(|word| !word.is_empty())
        .collect()
}

impl Board {
    fn new(filter: &str) -> Self {
        Self { labels: parse_labels(filter), selected: 0 }
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
    }
}
