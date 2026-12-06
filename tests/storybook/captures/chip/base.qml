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
        background: Rectangle {
            color: chipControl.hovered ? "#eeeeee" : "#dddddd"
            radius: 4
        }
        contentItem: Item {
            implicitWidth: Math.ceil(face.implicitWidth)
            implicitHeight: face.implicitHeight

            // <span class="face" node="n3">
            Rectangle {
                id: face
                width: parent.width
                height: parent.height
                implicitWidth: 80
                implicitHeight: 20
                color: chipControl.hovered ? "#cccccc" : "#bbbbbb"

                // <i class="mark" node="n4">
                Item {
                    id: mark
                    x: 4
                    width: 8
                    height: 8
                }
            }
        }
    }

    // <p class="note" node="n5">
    Text {
        id: note
        text: "Chip"
        Layout.fillWidth: true
    }

    // <span class="where" node="n8">
    Text {
        id: where
        text: "mark at " + mark.x
        visible: mark.visible
    }

    // <ul class="tags" node="n6">
    Flow {
        id: tags
        Layout.fillWidth: true
        spacing: 2

        // <li class="tag" node="n7">
        Rectangle {
            id: tag
            width: parent.width / 2
            height: 12
            color: "#88aaff"
        }
    }
}
