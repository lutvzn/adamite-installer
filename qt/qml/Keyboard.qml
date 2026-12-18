import QtQuick
import adamite

// As wide as the window, with keys the same size as in adamite-keyboard.
Rectangle {
    id: keyboard
    // The last ones stay while it slides away.
    property var keys: null
    readonly property var now: Look.ui.keys
    readonly property real gap: 6
    readonly property real step: (width - gap) / 20
    readonly property real high: (height - gap) / 4
    // The finger has to move this far to the next letter above a held key.
    readonly property real accentWidth: 48
    onNowChanged: if (now) keys = now
    Component.onCompleted: keys = now
    color: "#1a201f"
    Repeater {
        model: keyboard.keys ? keyboard.keys.faces.length : 0
        Rectangle {
            id: key
            required property int index
            readonly property var face: keyboard.keys.faces[index]
            x: keyboard.gap + face.column * keyboard.step
            y: keyboard.gap + face.row * keyboard.high
            width: face.width * keyboard.step - keyboard.gap
            height: keyboard.high - keyboard.gap
            radius: 10
            color: face.on ? Look.chosen : face.plain ? Look.button : Look.line
            border { width: face.here ? 3 : 0; color: "white" }
            Accessible.role: Accessible.Button
            Accessible.name: face.name
            Text {
                anchors.centerIn: parent
                text: key.face.label
                color: Look.text
                font { pixelSize: key.face.label.length > 1 ? 18 : 22; weight: Font.Medium }
            }
            Icon {
                anchors.centerIn: parent
                visible: key.face.icon !== ""
                name: key.face.icon
                size: 26
                color: key.face.icon === "shift-lock" ? Look.accent : Look.text
            }
            // Every finger, because the next key is pressed before the last one is let go.
            MultiPointTouchArea {
                property double last: 0
                anchors.fill: parent
                maximumTouchPoints: 1
                touchPoints: TouchPoint { id: finger }
                onPressed: {
                    const now = Date.now()
                    App.touchKey(key.index, now - last < 400)
                    last = now
                }
                onUpdated: App.slideKey(Math.round((finger.x - finger.startX) / keyboard.accentWidth))
                onReleased: App.releaseKey(key.index)
                onCanceled: App.releaseKey(key.index)
            }
        }
    }
    Rectangle {
        id: accents
        readonly property var about: keyboard.keys ? keyboard.keys.accents : null
        readonly property real edge: about ? keyboard.gap + about.column * keyboard.step : 0
        visible: !!about
        width: letters.width
        height: 56
        x: Math.max(0, about && about.toLeft ? edge - keyboard.gap - width : edge)
        y: about ? about.row * keyboard.high - 60 : 0
        radius: 10
        color: "#2e3736"
        Row {
            id: letters
            Repeater {
                model: accents.about ? accents.about.chars : []
                Rectangle {
                    required property int index
                    required property string modelData
                    readonly property bool now: !!accents.about && accents.about.now === index
                    width: keyboard.accentWidth
                    height: 56
                    radius: 10
                    color: now ? Look.accent : "transparent"
                    Text {
                        anchors.centerIn: parent
                        text: parent.modelData
                        color: parent.now ? Look.background : Look.text
                        font { pixelSize: 22; weight: Font.Medium }
                    }
                }
            }
        }
    }
}
