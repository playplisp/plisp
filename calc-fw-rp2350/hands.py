#!/usr/bin/env python3
"""Presses the frankenp'lisp's keys over USB (demo image) and checks what the calculator does.

Everything but the pins and the wires is the path of a real key. Usage: hands.py /dev/ttyACM0 OUTDIR
Writes OUTDIR/hands.log and a PBM of each screen it asks for; exit 0 when every step did what it should.
"""
import os, re, select, sys, termios, time

C, UP, ENTER, DOWN = 30, 31, 32, 33
DEV, OUT = sys.argv[1], sys.argv[2]
os.makedirs(OUT, exist_ok=True)
fd = os.open(DEV, os.O_RDWR | os.O_NOCTTY)
a = termios.tcgetattr(fd)
a[0] = a[1] = a[3] = 0
a[2] = termios.CS8 | termios.CREAD | termios.CLOCAL
a[4] = a[5] = termios.B115200  # never 1200: that asks for boot mode
termios.tcsetattr(fd, termios.TCSANOW, a)
log = open(f"{OUT}/hands.log", "wb")
text = ""


def listen(seconds):
    global text
    end = time.time() + seconds
    while (left := end - time.time()) > 0:
        if select.select([fd], [], [], left)[0]:
            data = os.read(fd, 4096)
            log.write(data)
            log.flush()
            text += data.decode("utf-8", "replace")


def send(*codes):
    os.write(fd, bytes(codes))


def tap(contact, held=0.08, after=0.35):
    send(0x80 + contact)
    listen(held)
    send(0x80 + contact)
    listen(after)


def screen(name):
    """The panel's picture as a set of rows of dots."""
    global text
    at = len(text)
    send(ord("s"))
    for _ in range(30):
        listen(0.1)
        if m := re.search(r"SCREEN ([0-9a-f]{6000})\r", text[at:]):
            break
    else:
        return None
    b = bytes.fromhex(m[1])
    rows = ["".join("1" if b[y // 8 * 200 + x] >> (y % 8) & 1 else "0" for x in range(200)) for y in range(120)]
    with open(f"{OUT}/{name}.pbm", "w") as f:
        f.write("P1\n200 120\n" + "\n".join(rows) + "\n")
    return rows


failed = 0


def check(what, ok):
    global failed
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)


def since(at, pattern):
    return re.search(pattern, text[at:]) is not None


listen(12)
print("before any key:", re.findall(r"(?:KEY|WIRES|DECK|MODE) .*", text) or "no key line")
quiet = not re.search(r"\] (KEY|WIRES) ", text)
check("no key and no touching wire is seen by itself", quiet)

at = len(text)
tap(7, after=1.5)
check("8 is named with its wires", since(at, r"KEY 8: row GP1, column GP6"))
check("the key test shows", since(at, r"MODE Test") or since(0, r"MODE Test"))
screen("1-key-test")

at = len(text)
tap(ENTER, held=1.0, after=3)  # leaving a slow app takes a second or two
check("ENTER held opens the app menu", since(at, r"MENU open"))
screen("2-menu")
for _ in range(20):
    tap(UP, after=0.15)
for _ in range(5):
    tap(DOWN, after=0.15)
screen("3-menu-moved")
at = len(text)
tap(ENTER, after=4)
m = re.search(r"\] APP (\S+)", text[at:])
check(f"ENTER starts the app ({m and m[1]})", m is not None and "MENU close" in text[at:])
screen("4-app")
tap(ENTER, after=0.5)
tap(13, after=0.3)
tap(UP, after=0.3)
screen("5-app-played")

at = len(text)
for _ in range(3):
    if since(at, r"APP system/calculator"):
        break
    tap(C, after=2.5)
check("C goes back to the Calculator", since(at, r"APP system/calculator"))
tap(0)
tap(C)
at = len(text)
for contact in (9, 21, 26, 18, 26, 19, 10, 28):
    tap(contact)
listen(1)
check("( + 1 2 ) = gives 3", since(at, r"\] => 3\r"))
screen("6-sum")

at = len(text)
tap(C, held=2.6, after=1)
rows = screen("7-off")
check("C held turns it off (blank)", rows is not None and len(set("".join(rows))) == 1)
tap(12, after=1)
rows = screen("8-on")
check("a key turns it on again", rows is not None and len(set("".join(rows))) == 2)

at = len(text)
listen(125)
check("the demo comes back after two quiet minutes", since(at, r"MODE Demo") and since(at, r"PLAY "))
send(0xFF)
bad = re.findall(r"\] (?:CRASH|AT |!!|SAFE).*", text)
check(f"no crash or error line {bad}", not bad)
check("no restart", len(re.findall(r"\] BOOT\r", text)) <= 1)
print("FAILED" if failed else "PASSED", failed)
sys.exit(1 if failed else 0)
