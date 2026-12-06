// node: n3

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import "eldur_fonts.js" as EldurFonts

Rectangle {
    color: "#cfe2ff"
    radius: 6
    implicitWidth: alertContent.implicitWidth + 66
    implicitHeight: alertContent.implicitHeight + 34
    border.width: 1
    border.color: "#9ec5fe"
    z: 1
    Layout.fillWidth: true
    antialiasing: Math.round(x * 64) % 64 === 0 && Math.round(y * 64) % 64 === 0 && Math.round(width * 64) % 64 === 0 && Math.round(height * 64) % 64 === 0

    ColumnLayout {
        id: alertContent
        spacing: 0
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.leftMargin: 17
        anchors.rightMargin: 49
        anchors.topMargin: 17

        // <h4 class="alert-heading" node="n4">
        Text {
            text: "Heads up!"
            textFormat: Text.PlainText
            color: "#052c65"
            font.family: EldurFonts.family("system-ui, sans-serif")
            font.pixelSize: 20
            font.weight: 500
            lineHeight: 30
            lineHeightMode: Text.FixedHeight
            transform: Translate {
                y: EldurFonts.shift("system-ui, sans-serif", 20, 500, false, 30)
            }
            bottomPadding: EldurFonts.slack(font, lineHeight)
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
            renderType: Text.NativeRendering
        }

        // <p node="n5">
        Text {
            text: "Something happened that you should know about."
            textFormat: Text.PlainText
            color: "#052c65"
            font.family: EldurFonts.family("system-ui, sans-serif")
            font.pixelSize: 16
            lineHeight: 24
            lineHeightMode: Text.FixedHeight
            transform: Translate {
                y: EldurFonts.shift("system-ui, sans-serif", 16, 400, false, 24)
            }
            bottomPadding: EldurFonts.slack(font, lineHeight)
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
            Layout.topMargin: 8
            renderType: Text.NativeRendering
        }
    }

    // node="n6"
    Button {
        id: buttonControl
        text: "×"
        palette.buttonText: "#000000"
        font.family: EldurFonts.family("Arial")
        font.pixelSize: 16
        background: Item {}
        topPadding: 20
        rightPadding: 16
        bottomPadding: 20
        leftPadding: 16
        implicitHeight: 56
        contentItem: Text {
            text: buttonControl.text
            font: buttonControl.font
            color: buttonControl.palette.buttonText
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
            renderType: Text.NativeRendering
        }
        Accessible.name: "Close"
        opacity: 0.5
        anchors.right: parent.right
        anchors.rightMargin: 1
        y: 1
    }
}
