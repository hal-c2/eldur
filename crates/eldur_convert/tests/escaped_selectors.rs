//! Selectors whose names end in an escaped character reach the converter's own
//! readings of them (which rules a created element may meet) intact.

use eldur_convert::{Options, convert_str};

/// `.a\ ` is the class "a " — its compound ends in an escaped space, which is
/// part of the name and not a descendant combinator.
#[test]
fn escaped_trailing_space_in_a_created_elements_rule_converts() {
    let html = r#"<!DOCTYPE html>
<style>.a\ {display:block}</style>
<div id="host"></div>
<script>
var e = document.createElement('span');
e.className = 'a ';
document.getElementById('host').appendChild(e);
</script>"#;
    let out = convert_str(html, &Options::default());
    assert!(
        out.files.iter().any(|f| f.path.as_os_str() == "Main.qml"),
        "{:?}",
        out.diagnostics
    );
}
