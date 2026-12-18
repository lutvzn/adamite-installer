import QtQuick
import QtQuick.Layouts
import adamite

// Names from disks and networks are never markup.
Text {
    Layout.fillWidth: true
    color: Look.text
    font.pixelSize: Look.size
    textFormat: Text.PlainText
    wrapMode: Text.Wrap
    visible: text !== ""
    Accessible.role: Accessible.StaticText
    Accessible.name: text
}
