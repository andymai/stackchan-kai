//! Each route in the firmware router has a row in `docs/http.md`.

const ROUTER: &str = include_str!("../../stackchan-firmware/src/net/http.rs");
const REFERENCE: &str = include_str!("../../../docs/http.md");

fn route(line: &str) -> Option<(&str, &str)> {
    let (method, rest) = line.trim().strip_prefix("(\"")?.split_once("\", \"")?;
    let (path, rest) = rest.split_once('"')?;
    (path.starts_with('/') && rest.contains("=>")).then_some((method, path))
}

fn has_row((method, path): (&str, &str)) -> bool {
    let path = format!("`{path}`");
    REFERENCE.lines().any(|line| {
        let mut cells = line.split('|').map(str::trim).skip(1);
        cells.next() == Some(method) && cells.next() == Some(path.as_str())
    })
}

#[test]
fn reference_lists_every_route() {
    let routes: Vec<_> = ROUTER.lines().filter_map(route).collect();
    assert!(routes.len() > 30, "found only {} routes", routes.len());
    let missing: Vec<_> = routes.into_iter().filter(|r| !has_row(*r)).collect();
    assert!(missing.is_empty(), "no row in docs/http.md: {missing:?}");
}
