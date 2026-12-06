// node: n3

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Shapes

Button {
    id: buttonControl
    text: "Eldur·probe·label"
    palette.buttonText: "#333333"
    font.family: "Nunito Sans"
    font.pixelSize: 14
    font.weight: 700
    background: Item {
        Shape {
            id: boxInset
            anchors.fill: parent

            ShapePath {
                strokeWidth: -1
                fillColor: "#26000000"
                fillRule: ShapePath.OddEvenFill

                PathRectangle {
                    width: boxInset.width
                    height: boxInset.height
                    radius: 42
                }

                PathRectangle {
                    x: 1
                    y: 1
                    width: Math.max(0, boxInset.width - 2)
                    height: Math.max(0, boxInset.height - 2)
                    radius: 41
                }
            }
        }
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
