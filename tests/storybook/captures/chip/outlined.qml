// node: n1

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

ColumnLayout {
    id: chip
    spacing: 4

    // <button class="chip" node="n2">
    Button {
        id: chipControl
        Layout.preferredWidth: 120
        Layout.preferredHeight: 32
        background: Item {
            implicitHeight: 32
        }
        contentItem: Item {
            implicitWidth: Math.ceil(face.implicitWidth)
            implicitHeight: face.implicitHeight

            // <span class="face" node="n3">
            RowLayout {
                id: face
                width: parent.width
                height: parent.height
                spacing: 2

                // <b class="label" node="n9">
                Text {
                    text: "Chip"
                    color: chipControl.hovered ? "#333333" : "#000000"
                }
            }
        }
    }

    // <p class="note" node="n5">
    Rectangle {
        id: note
        color: "#ff0000"
        Layout.fillWidth: true
        Layout.preferredHeight: 6
    }

    // <ul class="tags" node="n6">
    Flow {
        id: tags
        Layout.fillWidth: true
        spacing: 2

        // <li class="tag" node="n7">
        Text {
            id: tag
            text: "tag"
            width: parent.width / 2
        }
    }
}
