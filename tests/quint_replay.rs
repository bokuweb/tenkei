#![cfg(not(target_arch = "wasm32"))]

use tenkei::quint::{QuintError, run_test};

#[test]
fn test_selector_is_an_identifier_and_cannot_widen_the_match() {
    assert!(matches!(
        run_test("", "replay", "candidate.*"),
        Err(QuintError::InvalidIdentifier),
    ));
}
