// node: n3

import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Shapes

Button {
    id: buttonControl
    text: "Button"
    palette.buttonText: "#333333"
    font.family: "Nunito Sans"
    font.pixelSize: 12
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
                    radius: 36
                }

                PathRectangle {
                    x: 1
                    y: 1
                    width: Math.max(0, boxInset.width - 2)
                    height: Math.max(0, boxInset.height - 2)
                    radius: 35
                }
            }
        }
    }
    topPadding: 10
    rightPadding: 16
    bottomPadding: 10
    leftPadding: 16
    implicitHeight: topPadding + bottomPadding + Math.max(1, buttonControlLabel.lineCount) * 12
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
