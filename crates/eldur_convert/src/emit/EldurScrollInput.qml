import QtQuick

// What moves a scroller besides a drag. A notch moves it 60px, whereas
// Flickable's own wheel flings; a wheel it cannot follow goes to the scroller
// around it, and a click makes it the one the keys move.
Item {
    id: input

    required property Flickable scroller
    // Where keys come through: the page's own takes those of fixed boxes too,
    // which sit beside it.
    property Item keySource: scroller
    // A box whose children this scroller moves without holding them.
    property Item overlaidOn: null
    // The runtime's say on a key first: a listener's `preventDefault` stops the move.
    property var keyGate: null
    // A key let go over no control is still the page's.
    property var keyUpGate: null
    // Whether the user moves it along each axis: `overflow-x: hidden` stops the
    // keys and the wheel sideways, not a script or a reveal.
    property bool userScrollsX: true
    property bool userScrollsY: true

    // What its handlers take, a tap on nothing among them, is no control.
    Accessible.ignored: true

    function moveTo(x, y) {
        const nextX = Math.max(0, Math.min(x, Math.max(0, scroller.contentWidth - scroller.width)));
        const nextY = Math.max(0, Math.min(y, Math.max(0, scroller.contentHeight - scroller.height)));
        const moved = nextX !== scroller.contentX || nextY !== scroller.contentY;
        scroller.contentX = nextX;
        scroller.contentY = nextY;
        return moved;
    }

    function userMoveTo(x, y) {
        return moveTo(userScrollsX ? x : scroller.contentX, userScrollsY ? y : scroller.contentY);
    }

    // The steps Chromium takes for each key: 40px an arrow, and a page less the
    // 40px it keeps in sight, or an eighth of a port too short for that.
    function keyStep(key) {
        const pageY = Math.max(scroller.height - 40, scroller.height * 0.875, 1);
        let x = scroller.contentX;
        let y = scroller.contentY;
        if (key === Qt.Key_Down) y += 40;
        else if (key === Qt.Key_Up) y -= 40;
        else if (key === Qt.Key_PageDown || key === Qt.Key_Space) y += pageY;
        else if (key === Qt.Key_PageUp) y -= pageY;
        else if (key === Qt.Key_Home) y = 0;
        else if (key === Qt.Key_End) y = scroller.contentHeight;
        else if (key === Qt.Key_Right) x += 40;
        else if (key === Qt.Key_Left) x -= 40;
        else return false;
        userMoveTo(x, y);
        return true;
    }

    // A click on a scroller inside belongs to that one, and one on what has or
    // takes focus keeps it; a click on anything else takes it off what had it.
    function holdsInner(point) {
        const held = input.Window.activeFocusItem;
        if (held && held !== input && !(held instanceof EldurScrollInput)) {
            const there = scroller.mapToItem(held, point.x, point.y);
            if (held.contains(there)) return true;
        }
        let at = scroller.contentItem;
        let p = scroller.mapToItem(at, point.x, point.y);
        for (;;) {
            const kid = at.childAt(p.x, p.y);
            if (!kid) return false;
            if (kid instanceof Flickable || (kid.enabled && kid.activeFocusOnTab === true)) return true;
            if (kid.enabled && kid.focusPolicy !== undefined && (kid.focusPolicy & Qt.ClickFocus)) return true;
            p = at.mapToItem(kid, p.x, p.y);
            at = kid;
        }
    }

    // On the scroller, because a key from a control inside bubbles up to it and
    // not to this sibling of the content.
    Connections {
        target: input.keySource.Keys
        function onPressed(event) {
            if (input.keyGate && !input.keyGate(event)) return;
            event.accepted = input.scroller.interactive && input.keyStep(event.key);
        }
        function onReleased(event) {
            if (input.keyUpGate) input.keyUpGate(event);
        }
    }

    // A focused box comes into view: not moved if it shows, to the nearest edge
    // if part does, centred if none does, as Chromium does.
    Connections {
        target: input.Window.window
        function onActiveFocusItemChanged() {
            // Dropped with its scroller: a created box can stop scrolling.
            if (!input) return;
            const item = input.Window.activeFocusItem;
            if (item && item !== input) input.reveal(item);
        }
    }

    function reveal(item) {
        let inside = false;
        for (let at = item; at && !inside; at = at.parent) {
            inside = at === scroller || at === overlaidOn;
        }
        if (!inside) return;
        const box = item.mapToItem(scroller, 0, 0);
        moveTo(scroller.contentX + along(box.x, item.width, scroller.width),
               scroller.contentY + along(box.y, item.height, scroller.height));
    }

    function along(start, size, port) {
        const end = start + size;
        if (start >= 0 && end <= port) return 0;
        if (end <= 0 || start >= port) return start - (port - size) / 2;
        return Math.abs(start) < Math.abs(end - port) ? start : end - port;
    }

    // A wheel this scroller cannot follow goes on to the one around it, as in
    // Chromium. It is passed on here, as one left unaccepted would reach the
    // Flickable's own wheel, which takes it without moving anything around.
    function wheeled(event) {
        const dx = event.pixelDelta.x || event.angleDelta.x / 2;
        const dy = event.pixelDelta.y || event.angleDelta.y / 2;
        event.accepted = scroller.interactive;
        for (let at = event.accepted ? input : null; at; at = at.outer()) {
            if (at.userMoveTo(at.scroller.contentX - dx, at.scroller.contentY - dy)) return;
        }
    }

    // The input of the nearest scroller around this one that the user moves.
    function outer() {
        return outerFrom(scroller.parent);
    }

    // A box the runtime made scroll holds its port beside its content, not
    // around it, as `eldurScrollPort`, which only such boxes declare: the walk
    // goes through an untyped parameter, as typed as Item qmllint 6.11 reports
    // the property missing.
    function outerFrom(item) {
        for (; item; item = item.parent) {
            const port = item.eldurScrollPort;
            const around = (port && port !== scroller ? port : item) as Flickable;
            if (!around || !around.interactive) continue;
            for (const kid of around.contentItem.children) {
                const other = kid as EldurScrollInput;
                if (other && other.scroller === around && other.enabled) return other;
            }
        }
        return null;
    }

    // A handler takes the wheel of one orientation, vertical unless told: a
    // wheel turned only sideways would otherwise reach the Flickable's own fling.
    WheelHandler {
        parent: input.scroller
        target: null
        onWheel: (event) => input.wheeled(event)
    }
    WheelHandler {
        parent: input.scroller
        target: null
        orientation: Qt.Horizontal
        onWheel: (event) => {
            // One turned both ways is the vertical handler's.
            if (event.angleDelta.y === 0 && event.pixelDelta.y === 0) input.wheeled(event);
        }
    }

    TapHandler {
        parent: input.scroller
        gesturePolicy: TapHandler.DragThreshold
        onTapped: (eventPoint) => {
            // With a layer, the press has been answered: a listener can have
            // prevented it, which nothing here can know.
            if (input.keyGate) return;
            if (!input.holdsInner(eventPoint.position)) input.forceActiveFocus();
        }
    }
}
