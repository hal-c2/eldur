// One inline run of an EldurLines. What every run has in common is written once:
// Qt compiles an enum on each object of a document at a cost that grows with how
// many it has, and a page has many runs.
import QtQuick

Text {
    // The stack the run's family was resolved from and what that gave
    // (`{ stack, family }`), set by the lines it is on: it moves with the run
    // to other lines, and the runtime replaces it when a script gives the run
    // a family, so that a face of the old stack no longer reaches it.
    property var eldurFont: null

    textFormat: Text.PlainText
    wrapMode: Text.WordWrap
    renderType: Text.NativeRendering
}
