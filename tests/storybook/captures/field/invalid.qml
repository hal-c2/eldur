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

    // <input id="email" class="form-control is-invalid" node="n5">
    TextField {
        id: email
        property real eldurCarry: Math.ceil(Layout.topMargin + 38) - Layout.topMargin - 38 + 0.000001

        color: "#212529"
        font.family: EldurFonts.family("system-ui, sans-serif")
        font.pixelSize: 16
        verticalAlignment: TextInput.AlignVCenter
        background: Rectangle {
            color: "#ffffff"
            radius: 6
            border.width: 1
            border.color: "#dc3545"
            antialiasing: Math.round(x * 64) % 64 === 0 && Math.round(y * 64) % 64 === 0 && Math.round(width * 64) % 64 === 0 && Math.round(height * 64) % 64 === 0
        }
        topPadding: 7
        rightPadding: 13
        bottomPadding: 7
        leftPadding: 13
        implicitHeight: 38
        implicitWidth: 232.72
        placeholderText: "name@example.com"
        placeholderTextColor: "#757575"
        inputMethodHints: Qt.ImhEmailCharactersOnly
        Accessible.name: "Email address"
        Layout.fillWidth: true
        Layout.topMargin: -blockFlow.eldurCarry
        renderType: Text.NativeRendering
    }

    // <div class="invalid-feedback" node="n6">
    Text {
        id: invalidFeedback
        property real eldurCarry: Math.ceil(Layout.topMargin + implicitHeight) - Layout.topMargin - implicitHeight + 0.000001

        text: "Please enter an email address."
        textFormat: Text.PlainText
        color: "#dc3545"
        font.family: EldurFonts.family("system-ui, sans-serif")
        font.pixelSize: 14
        lineHeight: 21
        lineHeightMode: Text.FixedHeight
        transform: Translate {
            y: EldurFonts.shift("system-ui, sans-serif", 14, 400, false, 21)
        }
        bottomPadding: EldurFonts.slack(font, lineHeight)
        wrapMode: Text.WordWrap
        Layout.fillWidth: true
        Layout.topMargin: 4 - email.eldurCarry
        renderType: Text.NativeRendering
    }
}
