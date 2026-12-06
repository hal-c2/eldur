//! Page code reaches the document only through the realm
//! (`docs/spec/script-worker.md`): page.js names no QML item.

use eldur_convert::{Input, NoResources, Options, Output, RootKind};

fn convert(html: &str) -> Output {
    let options = Options {
        root: RootKind::Item,
        source_comments: false,
        ..Options::default()
    };
    eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: "index.html".to_owned(),
        },
        &options,
        &mut NoResources,
    )
}

fn page_js(out: &Output) -> &str {
    out.files
        .iter()
        .find(|f| f.path == std::path::Path::new("page.js"))
        .and_then(|f| std::str::from_utf8(&f.contents).ok())
        .expect("page.js")
}

#[test]
fn a_literal_lookup_is_the_runtimes_to_answer() {
    let out = convert(
        "<div><p id='p'>x</p><button id='b'>go</button></div>\
         <script>document.getElementById('p').textContent = 'y';\
         document.querySelector('#b').addEventListener('click', function () {});</script>",
    );
    let js = page_js(&out);
    assert!(js.contains("Eldur.document.getElementById('p')"), "{js}");
    assert!(js.contains("Eldur.document.querySelector('#b')"), "{js}");
    // Neither the item's id nor a wrap of it: the realm holds no item.
    for named in ["Eldur.wrap(p)", "Eldur.wrap(b)", "p.text", "Page.p", "rootItem.p"] {
        assert!(!js.contains(named), "{named} in\n{js}");
    }
    // The listener hears its click through the runtime's dispatch, not a
    // handler the converter wired to the button.
    let qml = out.main_qml().expect("Main.qml");
    assert!(!qml.contains("__eldur_on_click"), "{qml}");
}
