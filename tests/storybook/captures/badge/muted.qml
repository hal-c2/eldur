// node: n1

import QtQuick

Rectangle {
    id: badge
    implicitWidth: label.implicitWidth + 16
    implicitHeight: label.implicitHeight + 4
    radius: 10
    color: "#f6f8fa"

    // <span class="label" node="n2">
    Text {
        id: label
        x: 8
        y: 2
        text: "New"
        color: "#57606a"
        font.pixelSize: 12
    }
}
