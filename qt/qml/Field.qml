import QtQuick
import QtQuick.Layouts
import adamite

Rectangle {
    id: box
    property string name
    property string placeholder
    property bool shown: false
    readonly property var about: Look.fixed.fields[name]
    readonly property bool here: Look.ui.focus === "Field(" + name + ")"
    Layout.fillWidth: true
    implicitHeight: 46
    radius: 10
    color: Look.button
    border { width: here ? 3 : 0; color: "white" }
    onHereChanged: if (here) input.forceActiveFocus()
    Component.onCompleted: {
        input.text = App.text(name)
        if (here)
            input.forceActiveFocus()
    }
    Text {
        anchors { fill: parent; leftMargin: 12; rightMargin: 12 }
        verticalAlignment: Text.AlignVCenter
        visible: input.text === ""
        text: box.placeholder
        color: Look.dim
        font.pixelSize: Look.size
    }
    TextInput {
        id: input
        anchors { fill: parent; leftMargin: 12; rightMargin: 12 }
        verticalAlignment: TextInput.AlignVCenter
        clip: true
        color: Look.text
        selectionColor: Look.chosen
        font.pixelSize: Look.size
        echoMode: box.about.secret && !box.shown ? TextInput.Password : TextInput.Normal
        inputMethodHints: box.about.secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText : Qt.ImhNone
        activeFocusOnTab: false
        Accessible.role: Accessible.EditableText
        Accessible.name: box.about.label
        Accessible.passwordEdit: box.about.secret
        Keys.priority: Keys.BeforeItem
        Keys.onPressed: event => Look.key(event, true)
        Keys.onReleased: event => Look.key(event, false)
        onTextChanged: App.edit(box.name, text)
        onActiveFocusChanged: if (activeFocus && !box.here) App.pressField(box.name, false)
        TapHandler {
            acceptedDevices: PointerDevice.TouchScreen
            onTapped: App.pressField(box.name, true)
        }
    }
    Connections {
        target: App
        function onTextSet(field, text) {
            if (field === box.name)
                input.text = text
        }
        function onTyped(letter) {
            if (!box.here)
                return
            input.remove(input.selectionStart, input.selectionEnd)
            input.insert(input.cursorPosition, letter)
        }
        function onErased() {
            if (!box.here)
                return
            const start = input.selectionStart
            input.remove(start === input.selectionEnd ? start - 1 : start, input.selectionEnd)
        }
        function onSwapped(letter) {
            if (!box.here)
                return
            const at = input.cursorPosition
            input.remove(at - 1, at)
            input.insert(at - 1, letter)
        }
    }
}
