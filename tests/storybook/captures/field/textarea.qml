// node: n3

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import "eldur_fonts.js" as EldurFonts

ColumnLayout {
    spacing: 0
    Layout.fillWidth: true
    Layout.maximumWidth: Number.POSITIVE_INFINITY

    EldurLines {
        id: blockFlow
        property real eldurCarry: Math.ceil(Layout.topMargin + implicitHeight) - Layout.topMargin - implicitHeight + 0.000001

        color: "#212529"
        font.family: EldurFonts.family("system-ui, sans-serif")
        font.pixelSize: 16
        lineHeight: 24
        Layout.fillWidth: true
        Layout.preferredHeight: implicitHeight

        // <label class="form-label" node="n4">
        Item {
            implicitWidth: formLabelBox.implicitWidth
            width: formLabelBox.width
            height: formLabelBox.height + 8

            Text {
                id: formLabelBox
                text: "Email address"
                textFormat: Text.PlainText
                color: "#212529"
                font.family: EldurFonts.family("system-ui, sans-serif")
                font.pixelSize: 16
                lineHeight: 24
                lineHeightMode: Text.FixedHeight
                transform: Translate {
                    y: EldurFonts.shift("system-ui, sans-serif", 16, 400, false, 24)
                }
                bottomPadding: EldurFonts.slack(font, lineHeight)
                wrapMode: Text.WordWrap
                width: Math.min(implicitWidth, blockFlow.width)
                renderType: Text.NativeRendering

                TapHandler {
                    onTapped: (eventPoint, button) => {
                        if (email.enabled) { email.forceActiveFocus(); }
                    }
                }
            }
        }
    }

    // <textarea id="email" class="form-control" node="n5">
    ScrollView {
        id: email
        property real eldurCarry: Math.ceil(Layout.topMargin + 86) - Layout.topMargin - 86 + 0.000001

        implicitWidth: 227.24
        implicitHeight: 86
        Layout.fillWidth: true
        Layout.topMargin: -blockFlow.eldurCarry

        TextArea {
            color: "#212529"
            font.family: EldurFonts.family("system-ui, sans-serif")
            font.pixelSize: 16
            wrapMode: TextEdit.Wrap
            background: Rectangle {
                color: "#ffffff"
                radius: 6
                border.width: 1
                border.color: "#dee2e6"
                antialiasing: Math.round(x * 64) % 64 === 0 && Math.round(y * 64) % 64 === 0 && Math.round(width * 64) % 64 === 0 && Math.round(height * 64) % 64 === 0
            }
            topPadding: 7
            rightPadding: 13
            bottomPadding: 7
            leftPadding: 13
            placeholderText: "name@example.com"
            placeholderTextColor: "#757575"
            Accessible.name: "Email address"
            renderType: Text.NativeRendering
        }
    }
}
