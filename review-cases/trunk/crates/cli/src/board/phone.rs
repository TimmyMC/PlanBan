fn title_line(title: &str, width: usize) -> String {
    title.to_owned()
}

fn heading(total: usize, ready: usize) -> String {
    format!("Issues ({total})")
}

fn matches(input: &str, label: &str) -> bool {
    input == label
}
