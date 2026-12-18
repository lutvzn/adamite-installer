import QtQuick
import QtQuick.Layouts
import adamite

// Covers the whole window.
Rectangle {
    color: Look.background
    Accessible.role: Accessible.Dialog
    Accessible.name: "Power"
    MouseArea { anchors.fill: parent }
    ColumnLayout {
        anchors.centerIn: parent
        spacing: 24
        Label {
            Layout.maximumWidth: 600
            text: Look.fixed.nothingYet
            horizontalAlignment: Text.AlignHCenter
        }
        RowLayout {
            Layout.alignment: Qt.AlignHCenter
            spacing: 12
            Repeater {
                model: [["PowerOff", "power", "Power off"], ["Reboot", "restart", "Restart"], ["Sleep", "moon", "Sleep"]]
                Button {
                    required property var modelData
                    name: modelData[0]
                    icon: modelData[1]
                    label: modelData[2]
                    iconSize: 48
                    upright: true
                    implicitWidth: 140
                    implicitHeight: 140
                }
            }
        }
        Button {
            Layout.alignment: Qt.AlignHCenter
            name: "Cancel"
            label: "Cancel"
            Component.onCompleted: forceActiveFocus()
        }
    }
}
