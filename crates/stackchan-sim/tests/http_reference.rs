//! Each route in the firmware router has a row in `docs/http.md`.
//!
//! The test reads files outside of its package, so it lives in a crate
//! that is not published.

const ROUTER: &str = include_str!("../../stackchan-firmware/src/net/http.rs");
const REFERENCE: &str = include_str!("../../../docs/http.md");

fn routes(line: &str) -> Vec<(&str, &str)> {
    let mut quoted = line.split('"').skip(1).step_by(2);
    let Some(method @ ("GET" | "POST" | "PUT")) = quoted.next() else {
        return Vec::new();
    };
    quoted
        .filter(|path| path.starts_with('/'))
        .map(|path| (method, path))
        .collect()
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
    let routes: Vec<_> = ROUTER.lines().flat_map(routes).collect();
    assert!(routes.len() > 30, "found only {} routes", routes.len());
    let missing: Vec<_> = routes.into_iter().filter(|r| !has_row(*r)).collect();
    assert!(missing.is_empty(), "no row in docs/http.md: {missing:?}");
}
