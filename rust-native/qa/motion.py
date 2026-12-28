"""Time isolated native commands and retain visible motion samples, never user files."""
import argparse
import ctypes as c
import json
import statistics
import subprocess
import time
from ctypes import wintypes as w
from pathlib import Path

from PIL import Image
from round2 import USER32 as u, command, message, spawn, terminal
from round6_editing import MONITOR_CALLBACK, focus_of
from smoke import matching_window, records, wait_until

k = c.WinDLL("kernel32")
k.GetProcessTimes.argtypes = [w.HANDLE] + [c.POINTER(c.c_ulonglong)] * 4
u.GetGuiResources.argtypes = [w.HANDLE, w.DWORD]
u.GetDpiForWindow.argtypes = [w.HWND]
u.SetWindowPos.argtypes = [w.HWND, w.HWND, c.c_int, c.c_int, c.c_int, c.c_int, w.UINT]
u.GetClientRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
u.ClientToScreen.argtypes = [w.HWND, c.POINTER(w.POINT)]
u.SetProcessDpiAwarenessContext(w.HANDLE(-4))


class MonitorInfo(c.Structure):
    _fields_ = [('size', w.DWORD), ('bounds', w.RECT), ('work', w.RECT), ('flags', w.DWORD)]


u.GetMonitorInfoW.argtypes = [w.HANDLE, c.POINTER(MonitorInfo)]


def secondary_display():
    available = []

    @MONITOR_CALLBACK
    def visit(monitor, _, rect, data):
        info = MonitorInfo()
        info.size = c.sizeof(info)
        if u.GetMonitorInfoW(monitor, c.byref(info)) and not info.flags & 1:
            r = info.work
            if r.right - r.left >= 1160 and r.bottom - r.top >= 720:
                available.append((r.left, r.top, r.right, r.bottom))
        return True

    assert u.EnumDisplayMonitors(None, None, visit, 0)
    if not available:
        raise RuntimeError('No secondary work area fits the test window. Primary display reserved.')
    return available[0]


def place(hwnd, work, width, height, capture=False):
    left, top, right, bottom = work
    x, y = (left + right - width) // 2, (top + bottom - height) // 2
    # SWP_NOACTIVATE | SWP_SHOWWINDOW. Do not move the system pointer.
    assert u.SetWindowPos(hwnd, -1 if capture else 0, x, y, width, height, 0x50)
    check_display(hwnd, work)


def check_display(hwnd, work):
    r = w.RECT()
    assert u.GetWindowRect(hwnd, c.byref(r))
    left, top, right, bottom = work
    assert left <= r.left < r.right <= right and top <= r.top < r.bottom <= bottom, work


def box(hwnd):
    r, p = w.RECT(), w.POINT()
    assert u.GetClientRect(hwnd, c.byref(r)) and u.ClientToScreen(hwnd, c.byref(p))
    return p.x, p.y, p.x + r.right, p.y + r.bottom


def cpu(child):
    ticks = [c.c_ulonglong() for _ in range(4)]
    assert k.GetProcessTimes(int(child._handle), *(c.byref(n) for n in ticks))
    return (ticks[2].value + ticks[3].value) / 10_000


def handles(child):
    return [u.GetGuiResources(int(child._handle), i) for i in (0, 1)]


def private_mib(child):
    # PROCESS_MEMORY_COUNTERS_EX ends with PrivateUsage (committed bytes).
    class Counters(c.Structure):
        _fields_ = [('cb', w.DWORD), ('faults', w.DWORD),
                    ('sizes', c.c_size_t * 8), ('private', c.c_size_t)]

    info = Counters()
    info.cb = c.sizeof(info)
    assert k.K32GetProcessMemoryInfo(w.HANDLE(int(child._handle)), c.byref(info), info.cb)
    return round(info.private / 1048576, 2)


def stress(host, child, log, root):
    """Repeatedly interrupt the current composition, then wait for cleanup."""
    history = []
    private = []
    for batch in range(8):
        for cmd in [122, 121, 123, 121, 153, 153] * 4:
            message(host, 0x111, cmd)
            time.sleep(.14)
        time.sleep(.65)
        history.append(handles(child))
        private.append(private_mib(child))
        print(batch, history[-1], flush=True)
    start = cpu(child)
    time.sleep(3)
    elapsed = cpu(child) - start
    events = [e['details'] for e in records(log) if e['stage'] == 'motion_present']
    result = dict(batches=history, private_mib=private, presentations=len(events), idle_3s_cpu_ms=elapsed,
                  after=handles(child))
    (root / 'stress.json').write_text(json.dumps(result, indent=2))
    assert all(e['hresult'] is None for e in events)
    assert all(last <= first + 2 for first, last in zip(history[0], history[-1])), history
    return result


def measure(host, ed, child, sidebar_only=False):
    def sample(commands, times, delay):
        arr = []
        start = cpu(child)
        for index in range(times):
            tic = time.perf_counter()
            message(host, 0x111, commands[index % len(commands)])
            arr.append(round(1000 * (time.perf_counter() - tic), 3))
            time.sleep(delay)
        time.sleep(.52)
        return dict(median=statistics.median(arr), maximum=max(arr), samples=arr,
                    cpu_ms=cpu(child) - start)

    def idle():
        start = cpu(child)
        time.sleep(2)
        return cpu(child) - start

    result = dict(dpi=u.GetDpiForWindow(host), size=box(host), idle_before=idle())
    result['private_mib_before'] = private_mib(child)
    result['first'] = sample([122, 121], 2, .32)
    result['handles_before'] = handles(child)
    if sidebar_only:
        result['side'] = sample([153], 60, .32)
        result['handles_after'] = handles(child)
        result['private_mib_after'] = private_mib(child)
        return result
    result['mode'] = sample([123, 121, 122, 121], 16, .32)
    result['side'] = sample([153], 12, .32)
    result['burst'] = sample([122, 121, 123, 121], 32, .015)
    assert u.IsWindowVisible(ed)
    original = message(ed, 2006)  # SCI_GETLENGTH in UTF-8 bytes
    times = []
    for _ in range(15):
        message(host, 0x111, 153)
        tic = time.perf_counter()
        message(ed, 0x102, ord("文"))
        times.append(round(1000 * (time.perf_counter() - tic), 3))
        assert message(ed, 2006) == original + 3
        message(ed, 2176)  # SCI_UNDO
        assert message(ed, 2006) == original
        time.sleep(.035)
    message(host, 0x111, 153)
    result['char'] = dict(median=statistics.median(times), maximum=max(times), samples=times)
    time.sleep(.8)
    result['idle_after'] = idle()
    result['handles_after'] = handles(child)
    result['private_mib_after'] = private_mib(child)
    return result


def area_of(hwnd):
    left, top, right, bottom = box(hwnd)
    return left, top, right - left, bottom - top


def shot(host, name, directory):
    from round21_flicker import visible_box, grab
    area = area_of(host)
    if not visible_box(host, area):
        return False
    image = Image.frombytes('RGB', area[2:], grab(area), 'raw', 'BGRX')
    image.save(directory / (name + ".png"))
    return True


def frames(name, hwnd, root, duration=.33, control=None):
    """Sample the composited desktop. Encode only after the motion ends."""
    from round21_flicker import visible_box, grab
    area = area_of(control or hwnd)
    assert visible_box(hwnd, area), (name, 'test client obscured')
    samples = []
    t = time.perf_counter()
    while time.perf_counter() - t < duration and len(samples) < 30:
        if not visible_box(hwnd, area):
            break
        samples.append((round((time.perf_counter() - t) * 1000), grab(area)))
        time.sleep(.012)
    assert samples, name
    colors = []
    for i, (ms, buf) in enumerate(samples):
        frame = Image.frombytes("RGB", area[2:], buf, "raw", "BGRX")
        frame.save(root / f"{name}-{i:02d}-{ms}.png", compress_level=1)
        if name in ('open', 'close'):
            colors.append(sum(n for n, color in frame.getcolors(1_000_000)
                              if color == (48, 146, 180)))
    if colors:
        # Exclude blending at the handoff. A success log alone cannot prove
        # the photo was in front of the viewer canvas during the transition.
        visible = [n for n in colors if n > 0]
        assert len(set(visible)) >= 3, colors
        assert (visible[-1] > visible[0]) == (name == 'open'), colors
    if control:
        assert len({buf for _, buf in samples}) >= 3, name
    print(name, len(samples), colors, flush=True)


def exercise(child, host, ed, pv, log, doc, root, work):
    from round3 import tree_children, activate
    from round8_appearance import begin, select_theme, apply

    def click(control, x, y):
        dpi = u.GetDpiForWindow(control) / 96
        pos = (round(y * dpi) << 16) | round(x * dpi)
        message(control, 0x201, 1, pos)
        message(control, 0x202, 0, pos)

    def seen(kind):
        return wait_until(lambda: any(e['stage'] == kind for e in records(log)), child)

    tree = u.GetDlgItem(host, 156)
    entries = tree_children(tree, 0)
    activate(tree, entries[1])
    seen('outline_navigate')
    frames('heading', host, root)
    activate(tree, entries[0])
    time.sleep(.7)
    before = doc.read_bytes()
    click(pv, 43, 123)
    frames('task', host, root)
    assert message(ed, 2007, before.index(b'[ ]') + 1) == ord('x')
    command(host, 103)
    seen('save_completed')
    time.sleep(.08)
    assert shot(host, 'saved', root)
    assert doc.read_bytes() == before.replace(b'[ ]', b'[x]', 1)
    time.sleep(.7)
    assert shot(host, 'after-save', root)
    sx, sy, right, bottom = box(u.GetDlgItem(host, 103))
    x, y, _, _ = box(host)
    save_rect = (sx - x, sy - y, right - x, bottom - y)
    icons = []
    for name in ['start', 'saved', 'after-save']:
        with Image.open(root / f'{name}.png') as im:
            icons.append(im.crop(save_rect).tobytes())
    assert icons[0] == icons[2] and icons[0] != icons[1]

    click(pv, 103, 230)
    seen('picture_displayed')
    viewer = wait_until(lambda: matching_window(child.pid, 'WimdPictureViewer'), child)
    check_display(viewer, work)
    frames('open', viewer, root)
    u.PostMessageW(viewer, 0x10, 0, 0)
    seen('picture_view_closed')
    frames('close', host, root)
    for name, cmd in [('single', 123), ('split', 121), ('fold', 153), ('unfold', 153)]:
        command(host, cmd)
        frames(name, host, root)

    command(host, 170)
    query = wait_until(lambda: u.GetDlgItem(host, 180), child)
    wait_until(lambda: focus_of(host) == query, child)
    arrow = u.GetDlgItem(host, 204)
    value = u.GetDlgItem(host, 181)
    if not u.IsWindowVisible(arrow):
        message(u.GetDlgItem(host, 202), 0xF5)  # Search source after preview focus
    wait_until(lambda: u.IsWindowVisible(arrow), child)
    message(arrow, 0xF5)  # BM_CLICK
    frames('replace', host, root, duration=.22, control=arrow)
    assert u.IsWindowVisible(value) and focus_of(host) == query
    for _ in range(3):
        message(arrow, 0xF5)
        time.sleep(.035)
    time.sleep(.16)
    assert not u.IsWindowVisible(value) and focus_of(host) == query
    message(u.GetDlgItem(host, 205), 0xF5)

    settings = begin(child, host)
    check_display(settings, work)
    select_theme(settings, 8)
    apply(child, settings, log, close=True)
    frames('theme', host, root, .56)
    assert shot(host, 'dark', root)
    place(host, work, 610, 570, capture=True)
    time.sleep(.2)
    command(host, 153)
    time.sleep(.38)
    assert shot(host, 'narrow', root)
    command(host, 153)
    time.sleep(.33)
    events = [e['details'] for e in records(log) if e['stage'] == 'motion_present']
    print(events)
    assert events and all(e['hresult'] is None for e in events)
    expected = {'mode', 'sidebar', 'heading', 'task', 'theme', 'zoom_in', 'zoom_out'}
    assert expected <= {e['kind'] for e in events}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('exe', type=Path)
    parser.add_argument('out', type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--perf', action='store_true')
    mode.add_argument('--sidebar', action='store_true')
    mode.add_argument('--stress', action='store_true')
    mode.add_argument('--frames', action='store_true')
    args = parser.parse_args()
    work = secondary_display()
    root = args.out.resolve()
    root.mkdir(parents=True, exist_ok=False)
    doc = root / 'sample.md'
    size = (960, 360) if args.frames else (260, 96)
    Image.new('RGB', size, (48, 146, 180)).save(root / 'scene.png')
    doc.write_text(''.join(f'# Chapter {i} 测试\n\n- [ ] 同步 task {i}\n\n![pic](scene.png)\n\n'
                           + ('Markdown 文字 **测试** abc 123\n\n' * 9)
                           for i in range(120)), encoding='utf-8')
    # Keep the initial ShowWindow hidden until we can place the owned HWND.
    info = subprocess.STARTUPINFO(dwFlags=subprocess.STARTF_USESHOWWINDOW, wShowWindow=0)
    child, host, ed, pv, log = spawn(args.exe.resolve(), root, doc, startupinfo=info)
    try:
        wait_until(lambda: any(e["stage"] == 'window_shown' for e in records(log)), child)
        place(host, work, 1160, 720, capture=args.frames)
        wait_until(lambda: any(e["stage"] == 'preview_first_draw' for e in records(log)), child)
        command(host, 121)
        command(host, 152)
        time.sleep(1)
        if args.frames:
            from round21_flicker import visible_box
            check_display(host, work)
            wait_until(lambda: visible_box(host, area_of(host)), child, 3)
        print('window', box(host), box(ed), box(pv), 'DPI', u.GetDpiForWindow(host),
              'visible', shot(host, 'start', root), flush=True)
        if args.frames:
            exercise(child, host, ed, pv, log, doc, root, work)
        elif args.perf or args.sidebar:
            result = measure(host, ed, child, args.sidebar)
            (root / 'perf.json').write_text(json.dumps(result, indent=2))
            print({k: v if not isinstance(v, dict) else v['median'] for k, v in result.items()})
        else:
            print(stress(host, child, log, root))
    finally:
        if child.poll() is None:
            u.PostMessageW(host, 0x10, 0, 0)
            terminal(child, root)
        assert child.returncode == 0


if __name__ == '__main__':
    main()
