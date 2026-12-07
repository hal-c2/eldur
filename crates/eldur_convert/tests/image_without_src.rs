//! An `<img>` with no `src` is converted to an empty box keeping its space.
//! On a page without scripts nothing can give it a source, which is worth a
//! warning; on a page with scripts one may (a file preview), and the runtime
//! draws the image it is given, so the converter says only that.

use eldur_convert::{Options, Severity, convert_str};

fn said(html: &str) -> Vec<(Severity, String)> {
    convert_str(html, &Options::default())
        .diagnostics
        .iter()
        .filter(|d| d.to_string().contains("<img"))
        .map(|d| (d.severity, d.to_string()))
        .collect()
}

#[test]
fn an_image_without_a_source_is_a_warning_on_a_page_without_scripts() {
    let said = said(r#"<img id="preview" alt="">"#);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, Severity::Warning, "{said:?}");
    assert!(said[0].1.contains("has no `src`"), "{said:?}");
}

#[test]
fn an_image_a_script_may_give_a_source_is_no_warning() {
    let said = said(
        r#"<img id="preview" alt=""><script>
document.getElementById("preview").src = "photo.png";
</script>"#,
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].0 < Severity::Warning, "{said:?}");
    assert!(
        said[0].1.contains("until a script gives it one"),
        "{said:?}"
    );
}

#[test]
fn an_image_without_a_source_is_a_warning_beside_a_details_alone() {
    // A `<details>` brings the runtime but no script that could give a source.
    let said = said(r#"<details><summary>More</summary>Text</details><img id="preview" alt="">"#);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, Severity::Warning, "{said:?}");
    assert!(said[0].1.contains("has no `src`"), "{said:?}");
}
