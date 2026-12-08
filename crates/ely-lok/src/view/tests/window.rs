use super::{live_view_of, until};

/// Three pages, split by page breaks.
const THREE_PAGES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
 <office:automatic-styles>
  <style:style style:name="P1" style:family="paragraph"><style:paragraph-properties fo:break-before="page"/></style:style>
 </office:automatic-styles>
 <office:body><office:text>
  <text:p>one</text:p>
  <text:p text:style-name="P1">two</text:p>
  <text:p text:style-name="P1">three</text:p>
 </office:text></office:body>
</office:document>"#;

#[test]
fn a_page_window_clamps_scroll_to_its_pages() {
    let Some(install) = crate::client::tests::install() else {
        eprintln!("SKIP: no pinned LOK build");
        return;
    };
    let cx = gpui::TestAppContext::single();
    cx.update(|app| {
        let (view, _) = live_view_of(app, &install, "three.fodt", THREE_PAGES);
        let shown = view.clone();
        let ready = until(&cx, || shown.read(app).pages().len() >= 3);
        assert!(ready, "three pages load");
        view.update(app, |view, cx| {
            let top = view.pages()[1].1;
            view.set_page_window(Some(1..3), cx);
            assert_eq!(view.page_window(), Some(1..3));
            view.scroll_by(0.0, 1_000_000.0, cx);
            assert_eq!(view.scroll().1, top, "the window's first page holds");
            view.scroll_by(0.0, -1_000_000.0, cx);
            let last = view.pages()[2];
            assert!(
                view.scroll().1 <= last.1 + last.3,
                "the window's last page holds"
            );
            view.set_page_window(None, cx);
            assert_eq!(view.page_window(), None);
        });
    });
}
