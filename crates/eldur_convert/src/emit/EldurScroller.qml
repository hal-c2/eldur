import QtQuick
import QtQuick.Controls.Basic

// A box with `overflow: auto` or `scroll`. The bars float over the content and
// take no layout width, as they do in the browser the pages are compared with;
// Basic shows them while the box scrolls.
Flickable {
    id: scrollBox

    property bool eldurSmooth: false
    // Whether an axis's overflow scrolls at all, for a script at least.
    property bool scrollsX: true
    property bool scrollsY: true
    // Whether the user can scroll at all, or only scripts can.
    property bool userScrolls: true
    // Whether the user scrolls along an axis: not one whose overflow is
    // `hidden`, which a script still scrolls.
    property bool userScrollsX: scrollsX
    property bool userScrollsY: scrollsY
    // A created box's scroller lies under the box's children, which stay the
    // box's: its bars go above them, on the box.
    property Item overlaidOn: null
    readonly property bool eldurChrome: true
    // The box's padding, which position: sticky keeps clear of.
    property real stickPadTop
    property real stickPadRight
    property real stickPadBottom
    property real stickPadLeft

    boundsBehavior: Flickable.StopAtBounds
    clip: true
    interactive: userScrolls
    flickableDirection: userScrollsX && userScrollsY ? Flickable.AutoFlickIfNeeded
        : userScrollsX ? Flickable.HorizontalFlick : Flickable.VerticalFlick
    ScrollBar.vertical: ScrollBar {
        readonly property bool eldurChrome: true
        enabled: scrollBox.userScrollsY
        visible: scrollBox.userScrolls
        parent: scrollBox.overlaidOn ?? scrollBox
        z: scrollBox.overlaidOn ? 1000 : 0
        x: scrollBox.overlaidOn ? scrollBox.x + scrollBox.width - width : 0
        y: scrollBox.overlaidOn ? scrollBox.y : 0
        height: scrollBox.height
    }
    ScrollBar.horizontal: ScrollBar {
        readonly property bool eldurChrome: true
        enabled: scrollBox.userScrollsX
        visible: scrollBox.userScrolls
        parent: scrollBox.overlaidOn ?? scrollBox
        z: scrollBox.overlaidOn ? 1000 : 0
        x: scrollBox.overlaidOn ? scrollBox.x : 0
        y: scrollBox.overlaidOn ? scrollBox.y + scrollBox.height - height : 0
        width: scrollBox.width
    }

    EldurScrollInput {
        scroller: scrollBox
        enabled: scrollBox.userScrolls
        userScrollsX: scrollBox.userScrollsX
        userScrollsY: scrollBox.userScrollsY
        overlaidOn: scrollBox.overlaidOn
    }
}
