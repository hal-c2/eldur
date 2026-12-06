// node: n3

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Shapes

Button {
    id: buttonControl
    text: "Button"
    palette.buttonText: "#ffffff"
    font.family: "Nunito Sans"
    font.pixelSize: 14
    font.weight: 700
    background: Rectangle {
        color: "#1ea7fd"
        radius: 42
        antialiasing: Math.round(x * 64) % 64 === 0 && Math.round(y * 64) % 64 === 0 && Math.round(width * 64) % 64 === 0 && Math.round(height * 64) % 64 === 0
    }
    topPadding: 11
    rightPadding: 20
    bottomPadding: 11
    leftPadding: 20
    implicitHeight: topPadding + bottomPadding + Math.max(1, buttonControlLabel.lineCount) * 14
    contentItem: Text {
        id: buttonControlLabel
        text: buttonControl.text
        font: buttonControl.font
        color: buttonControl.palette.buttonText
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        wrapMode: Text.WordWrap
        renderType: Text.NativeRendering
    }

    FontMetrics {
        id: buttonControlWords
        font: buttonControl.font
    }
}
