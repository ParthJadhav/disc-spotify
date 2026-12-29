"""Small Tk front-end; the upstream CLI still owns every destructive operation."""
from contextlib import redirect_stderr, redirect_stdout
import io
import os
from pathlib import Path
import queue
import re
import sys
import threading
import time

from release_layout import release_root

# A windowed PyInstaller process has no standard streams. Upstream ui.py reads
# stdout.isatty() at import time, before our per-run progress adapter is installed.
if sys.stdout is None:
    sys.stdout = io.StringIO()
if sys.stderr is None:
    sys.stderr = io.StringIO()
if getattr(sys, 'frozen', False) and sys.platform == 'darwin':
    # Use macOS's CA bundle, never the build machine's Python install path.
    os.environ.setdefault('SSL_CERT_FILE', '/etc/ssl/cert.pem')



def _bundle_development_env():
    """A double-clicked app has no shell to export DISC_DEV_SSH. A development bundle (packaged only with the explicit
    dev opt-in and named -devkey/-devssh) says so in its pinned manifest; mirror that into the environment before
    disc_installer and the recipe read it at import. Release bundles carry neither flag, so nothing changes for them."""
    import json
    root = release_root()
    try:
        pin = root / 'component-manifest.json'
        if pin.is_symlink() or not pin.is_file():
            return
        manifest = json.loads(pin.read_text())
    except (OSError, ValueError, RecursionError):
        return
    if not isinstance(manifest, dict):
        return
    if manifest.get('development_ssh_at_boot'):
        os.environ['DISC_DEV_SSH'] = '1'
    if manifest.get('development_update_key'):
        os.environ['DISC_DEV_KEY'] = '1'


_bundle_development_env()
import disc_installer as cli
from product import DISCLAIMER, PRODUCT_NAME
from diskos_installer import platform_probe, ui
from diskos_installer.errors import WAIT_THEN_RECOVER
from diskos_installer.reporter import QueueReporter

BUILD_STOPPED = 'Image verification failed. Nothing was written to the DISC.'
# Windows binds the mask-ROM DISC to WinUSB once, as its own explicit step. Read at call time so tests can patch it.
WINDOWS = sys.platform == 'win32'
DRIVER = 'setup-driver'
DRIVER_MISSING = ('The DISC needs the Windows USB driver first. Nothing was written to the DISC. '
                  'Choose Start Over, then Set Up USB Driver… with the DISC still in flash mode.')


def computer():
    return 'PC' if WINDOWS else 'Mac'


def failure_summary(message):
    """Keep the recovery log visible even for long or multiline diagnostics."""
    if message.startswith(BUILD_STOPPED):
        return '[E232] ' + BUILD_STOPPED + ' See details below.'
    if len(message) <= 150 and message.count('\n') < 2:
        return message
    code = re.match(r'\[[EF]\d{3}\] ', message)
    prefix = code[0] if code else ''
    if WAIT_THEN_RECOVER in message:
        return prefix + ('Keep the DISC powered and connected for at least 25 minutes. '
                         'Follow the recovery instructions in the details below.')
    return prefix + 'Installer stopped. Read the details below before taking further action.'


class Transcript(io.StringIO):
    """Bounded terminal output, including the upstream confirmation summary."""
    def __init__(self, events):
        super().__init__()
        self.events = events

    def write(self, text):
        self.events.put(('log', {'line': text}))
        if self.tell() > 16384:
            tail = self.getvalue()[-8192:]
            self.seek(0)
            self.truncate()
            super().write(tail)
        return super().write(text)


class DiskOSBackend:
    def __init__(self, report=print):
        self.report = report

    def obtain(self, command, path, download, cancelled, publish_lock):
        cli.require_flash_host()
        if path is None and not download:
            raise ValueError('Choose a FiiO V2.57 zip or Download from FiiO.')
        cli.check_portable_tools()
        if command == 'install':
            cli.check_install_components()
        return cli.obtain_firmware(path, download, Path.home() / '.disc-spotify/firmware',
                                   cancelled, publish_lock, self.report)

    def count(self):
        # Upstream filters a108:eaef; no other hardware inventory is requested.
        return platform_probe.maskrom_count()

    def driver_ready(self):
        """Windows only: is the one mask-ROM DISC already bound to WinUSB? Read-only inventory."""
        from diskos_installer import windows_usb
        try:
            return windows_usb.inventory()['state'] == 'winusb'
        except OSError as error:
            raise ValueError('Cannot read the Windows USB driver state. Reconnect the DISC and try again.') from error

    def setup_driver(self, events, confirm):
        # The CLI maps both success and reboot_required to exit 0. Keep the
        # structured result under the same upstream machine-wide lock.
        from diskos_installer import __main__ as upstream, windows_usb
        cli.check_portable_tools()
        with upstream._Lock():
            return windows_usb.setup_driver(
                lambda line: events.put(('log', {'line': line})),
                lambda: confirm('Set up WinUSB for the DISC? Windows will ask for administrator approval. '
                                'This will not flash the player.'))

    def run(self, command, firmware, events, confirm):
        from diskos_installer import __main__ as upstream
        transcript = Transcript(events)
        original_confirm, original_error = ui.confirm, ui.err
        original_reporter = upstream.CLIReporter
        failure = None
        prompted = False

        def report_error(message):
            # diskOS renders its coded exception here, then returns an exit code.
            # Keep the full recovery action in the terminal state as well as the log.
            nonlocal failure
            failure = str(message)
            original_error(message)

        def dialog(prompt, default=False):
            # This IS ui.confirm's GUI implementation, not an auto-yes. Keep the
            # CLI's complete summary and invoke a fresh modal for every prompt.
            nonlocal prompted
            prompted = True
            return confirm(transcript.getvalue()[-8192:] + '\n' + prompt)

        try:
            ui.confirm, ui.err = dialog, report_error
            upstream.CLIReporter = lambda: QueueReporter(events)
            with redirect_stdout(transcript), redirect_stderr(transcript):
                result = cli.run_diskos(command, firmware)
            if result not in (0, 3) and failure:
                if not prompted and failure.startswith('[E232]'):
                    failure = BUILD_STOPPED + '\n' + failure
                raise ValueError(failure)
            return result
        finally:
            ui.confirm, ui.err = original_confirm, original_error
            upstream.CLIReporter = original_reporter


class Controller:
    """One run at a time. Widgets only consume events on Tk's main thread."""
    TERMINAL = {'welcome', 'done', 'cancelled', 'failed', 'restart'}

    def __init__(self, backend=None):
        self.backend = backend or DiskOSBackend(self._download_status)
        self.events = queue.Queue()
        self.state = 'welcome'
        self.command = 'install'
        self.worker = None
        self.lock = threading.Lock()
        self.cancelled = threading.Event()
        self.answer_ready = threading.Event()
        self.answer = False

    def _download_status(self, message):
        with self.lock:
            if not self.cancelled.is_set():
                self.events.put(('status', {'message': message}))

    def _state(self, state, message):
        self.state = state
        self.events.put(('state', {'state': state, 'message': message}))

    def start(self, command, path=None, download=False):
        if command not in {'install', 'restore-stock'}:
            raise ValueError('Unsupported guided operation.')
        self._start_worker(command, self._run, path, download)

    def start_driver(self):
        if not WINDOWS:
            raise ValueError('USB driver setup is only needed on Windows.')
        self._start_worker(DRIVER, self._run_driver)

    def _start_worker(self, command, target, *args):
        with self.lock:
            if self.state not in self.TERMINAL or (self.worker and self.worker.is_alive()):
                raise ValueError('An installation is already active.')
            self.command = command
            self.cancelled.clear()
            if command == DRIVER:
                self._state('driver', 'Checking the USB driver. Nothing is flashed.')
            else:
                self._state('preparing', 'Checking / downloading the official FiiO V2.57 zip…')
            self.worker = threading.Thread(target=target, args=args, daemon=False)
            try:
                self.worker.start()
            except RuntimeError as error:
                self._state('failed', f'Could not start the installer. Close other apps and try again. ({error})')

    def _run_driver(self):
        try:
            result = self.backend.setup_driver(self.events, self._confirm)
            if result.get('reboot_required'):
                self._state('restart', result['message'])
            elif result.get('aborted'):
                self._state('cancelled', result['message'])
            else:
                self._state('done', result['message'])
        except (Exception, SystemExit) as error:
            with self.lock:
                self._state('failed', str(error))

    def _confirm(self, summary):
        driver = self.command == DRIVER
        with self.lock:
            self.answer = False
            self.answer_ready.clear()
            self._state('confirm', 'Read the summary and confirm before the driver changes.' if driver else
                        'Read the upstream summary and confirm before flashing.')
            self.events.put(('confirm', {'summary': summary, 'driver': driver}))
        self.answer_ready.wait()
        with self.lock:
            accepted = self.answer
            if driver:
                self._state('driver', 'Approve the Windows prompt if asked.' if accepted else 'Cancelling driver setup.')
            else:
                self._state('running', f'Keep connected. Do not close the app or let the {computer()} sleep.')
            return accepted

    def resolve(self, accepted):
        with self.lock:
            if self.state != 'confirm' or self.answer_ready.is_set():
                return False
            self.answer = accepted is True
            self.answer_ready.set()
            return True

    def cancel(self):
        with self.lock:
            if self.state not in {'preparing', 'waiting'}:
                return False
            self.cancelled.set()
            self._state('cancelling', 'Cancelling… Waiting for the current check or download read to finish.')
            return True

    def _run(self, path, download):
        try:
            firmware = self.backend.obtain(self.command, path, download, self.cancelled, self.lock)
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                    return
                self._state('waiting', 'Power OFF the DISC. Hold Vol-Down while plugging in USB. '
                            'Waiting for exactly one DISC in flash mode (a108:eaef)…')
            while not self.cancelled.is_set():
                count = self.backend.count()
                if count < 0:
                    if WINDOWS:
                        raise ValueError('Windows could not check the USB connection. Reconnect the DISC and try again.')
                    raise ValueError('Cannot check flash mode. Reopen the complete app bundle; '
                                     'its bundled libusb may be missing or blocked.')
                if count > 1:
                    raise ValueError('More than one DISC is in flash mode. Connect only one and retry.')
                if count == 1:
                    if WINDOWS and not self.backend.driver_ready():
                        raise ValueError(DRIVER_MISSING)
                    break
                self.cancelled.wait(1)
            # Serialize cancel vs. entry into the non-cancellable upstream flow.
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                    return
                self._state('running', 'Building locally, then flashing and verifying (~20 minutes). '
                            f'Keep connected; do not let the {computer()} sleep.')
            result = self.backend.run(self.command, firmware, self.events, self._confirm)
            if result == 0:
                self._state('done', 'Verified. Power-cycle the DISC.' + (
                    f'\nConnect to Wi-Fi, open {PRODUCT_NAME} → Sign in, and enter the code at '
                    'https://spotify.com/pair. Spotify Premium is required.'
                    if self.command == 'install' else '\nStock firmware restored. Saved data is not erased.'))
            elif result == 3:
                self._state('cancelled', 'Cancelled at the upstream confirmation. Nothing flashed.')
            else:
                raise ValueError(f'Installer stopped (exit {result}). Read the details below. '
                                 'Do not retry an uncertain write automatically.')
        except (Exception, SystemExit) as error:
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                else:
                    self._state('failed', str(error))


# What each stage tells the user. The controller's full messages stay in Details.
OFFICIAL_SOURCE = 'Official FiiO V2.57'


def checklist():
    return ('Charge the DISC and back up your files.',
            f'Allow several GB of free space and keep the {computer()} awake.')


PREREQUISITE = 'Your DISC needs full FiiO V2.57, including kernel and recovery.'
NOTICE = 'Pre-release. ' + DISCLAIMER
RESTORE_WARNING = (f'Saved files and your Spotify login stay on the DISC. '
                   f'To remove the login, sign out in {PRODUCT_NAME} first.')
STATUS = {
    'preparing': 'Checking the firmware…',
    'waiting': 'Waiting for one DISC in flash mode…',
    'cancelling': 'Cancelling…',
    'confirm': 'Waiting for your answer…',
    'running': 'Working…',
    'driver': 'Setting up the USB driver…',
}


def stage_text(state, command, message=''):
    """(headline, intro, lines, numbered) for one stage: only what matters right now."""
    install, driver = command == 'install', command == DRIVER
    if state == 'driver':
        return ('Setting up the USB driver', 'Nothing is flashed. Windows may ask for administrator approval.',
                (), False)
    if driver and state == 'confirm':
        return ('Confirm driver setup', 'Read the summary before you choose OK. Cancel is the default '
                'and changes nothing.', (), False)
    if driver and state == 'restart':
        return 'Restart Windows', message, (), False
    if driver and state == 'done':
        return 'USB driver is ready', 'Keep the DISC connected and return to setup.', (), False
    if driver and state == 'failed':
        return 'Driver setup stopped', failure_summary(message), (), False
    if state == 'preparing':
        return ('Preparing firmware', 'Nothing is written to the DISC yet. Keep the ZIP and image private.',
                (), False)
    if state == 'waiting':
        return ('Connect the DISC in flash mode', 'Connect only one DISC.',
                ('Power off the DISC.', 'Hold Volume Down.', f'Keep holding it and plug the DISC into this {computer()}.'), True)
    if state == 'cancelling':
        return 'Cancelling', 'Finishing the current check. Nothing is written to the DISC.', (), False
    if state == 'confirm':
        return ('Confirm to flash', 'Read the summary before you choose OK. Cancel is the default '
                'and writes nothing.', (), False)
    if state == 'running':
        return (f'Installing {PRODUCT_NAME}' if install else 'Restoring stock firmware',
                'This takes about 20 minutes.',
                ('Keep the DISC connected.', f'Keep this window open and the {computer()} awake.'), False)
    if state == 'done':
        if install:
            return (f'{PRODUCT_NAME} is installed', 'Verified on the DISC.',
                    ('Power-cycle the DISC.', f'Join Wi-Fi, then open {PRODUCT_NAME} → Sign in.',
                     'Enter the code at https://spotify.com/pair. Spotify Premium is required.'), True)
        return 'Stock firmware restored', 'Verified. Power-cycle the DISC. Saved files are not erased.', (), False
    if state == 'cancelled':
        return 'Cancelled', message or 'Nothing was flashed.', (), False
    if state == 'failed':
        return 'Installer stopped', failure_summary(message), (), False
    if install:
        return f'Install {PRODUCT_NAME}', '', (PREREQUISITE, *checklist()), False
    return 'Restore stock firmware', RESTORE_WARNING, checklist(), False


def source_text(raw):
    if not raw.strip():
        return OFFICIAL_SOURCE, 'Automatic download and verification', 'Choose ZIP…'
    path = Path(raw.strip()).expanduser()
    name = path.name if len(path.name) <= 24 else path.name[:12] + '…' + path.name[-11:]
    return name, 'Local ZIP · Verified before use', 'Use Download'


class App:
    WRAP = 500
    BUSY = {'preparing', 'waiting', 'cancelling', 'confirm', 'running', 'driver'}
    ACCENT = {'done': '#34a853', 'failed': '#d93025'}

    def __init__(self, root, controller=None):
        import tkinter as tk
        from tkinter import font, ttk
        from tkinter.scrolledtext import ScrolledText
        self.root, self.controller = root, controller or Controller()
        self.ttk = ttk
        self.started = None
        self.operation = None    # What the current run does; None until a run starts.
        self.dismissed = False   # A finished run was acknowledged; show the start view again.
        self.message = ''
        self.shown = None
        self.command = tk.StringVar(root, value='install')
        self.path = tk.StringVar(root)   # Empty: the official download.
        self.show_details = tk.BooleanVar(root, value=False)
        aqua = root.tk.call('tk', 'windowingsystem') == 'aqua'
        self.muted = 'systemSecondaryLabelColor' if aqua else '#5f6368'
        base = font.nametofont('TkDefaultFont')
        family, size = base.cget('family'), abs(base.cget('size')) or 13
        title = font.Font(root=root, family=family, size=size + 7, weight='bold')
        self.strong = font.Font(root=root, family=family, size=size, weight='bold')
        self.small = font.Font(root=root, family=family, size=max(size - 2, 10))
        root.title(f'{PRODUCT_NAME} Installer')
        body = ttk.Frame(root, padding=(28, 22, 28, 18))
        body.pack(fill='both', expand=True)
        body.columnconfigure(0, weight=1)
        self.body = body

        header = ttk.Frame(body)
        header.grid(row=0, column=0, sticky='ew')
        background = ttk.Style(root).lookup('TFrame', 'background') or root.cget('background')
        self.record = tk.Canvas(header, width=48, height=48, highlightthickness=0, borderwidth=0,
                                background=background)
        self.record.pack(side='left')
        self._draw_record(background)
        names = ttk.Frame(header)
        names.pack(side='left', padx=(14, 0))
        self.headline = ttk.Label(names, font=title, wraplength=self.WRAP - 70)
        self.headline.pack(anchor='w')
        self.subtitle = ttk.Label(names, foreground=self.muted)
        self.subtitle.pack(anchor='w')
        ttk.Separator(body).grid(row=1, column=0, sticky='ew', pady=(16, 10))

        self.intro = ttk.Label(body, wraplength=self.WRAP, justify='left')
        self.intro.grid(row=3, column=0, sticky='w', pady=(6, 0))
        self.lines = ttk.Frame(body)
        self.lines.grid(row=4, column=0, sticky='ew', pady=(4, 0))

        # Start view: firmware source, what the button does, and the notice.
        self.welcome = ttk.Frame(body)
        self.welcome.grid(row=5, column=0, sticky='ew', pady=(14, 0))
        self.welcome.columnconfigure(0, weight=1)
        source = ttk.Frame(self.welcome, padding=(0, 6))
        source.grid(row=0, column=0, sticky='ew')
        source.columnconfigure(0, weight=1)
        self.source_name = ttk.Label(source, font=self.strong, wraplength=self.WRAP - 185)
        self.source_name.grid(row=0, column=0, sticky='w')
        self.source_detail = ttk.Label(source, font=self.small, foreground=self.muted, wraplength=self.WRAP - 185)
        self.source_detail.grid(row=1, column=0, sticky='w')
        self.source_button = ttk.Button(source, command=self.switch_source)
        self.source_button.grid(row=0, column=1, rowspan=2, padx=(12, 0))
        hint = ttk.Label(self.welcome, text='You’ll confirm before anything is written to the DISC.')
        hint.grid(row=1, column=0, sticky='w', pady=(12, 0))
        self.notice = ttk.Label(self.welcome, text=NOTICE, font=self.small, foreground=self.muted,
                                wraplength=self.WRAP, justify='left')
        self.notice.grid(row=2, column=0, sticky='w', pady=(8, 0))
        self.inputs = []
        if WINDOWS:
            # A separate, explicit step: binds only the mask-ROM DISC to WinUSB. Never downloads or flashes.
            driver = ttk.Frame(self.welcome, padding=(0, 6))
            driver.grid(row=3, column=0, sticky='ew', pady=(10, 0))
            driver.columnconfigure(0, weight=1)
            ttk.Label(driver, text='First use only. Turn off the DISC, hold Volume Down and connect USB.',
                      font=self.small, foreground=self.muted, wraplength=self.WRAP - 185,
                      justify='left').grid(row=0, column=0, sticky='w')
            self.driver_button = ttk.Button(driver, text='Set Up USB Driver…', command=self.setup_driver)
            self.driver_button.grid(row=0, column=1, padx=(12, 0))
            self.inputs.append(self.driver_button)

        # Busy view: progress, the latest status line and elapsed time.
        self.activity = ttk.Frame(body)
        self.activity.grid(row=6, column=0, sticky='ew', pady=(16, 0))
        self.activity.columnconfigure(0, weight=1)
        self.bar = ttk.Progressbar(self.activity, mode='indeterminate')
        self.bar.grid(row=0, column=0, columnspan=2, sticky='ew')
        self.status = ttk.Label(self.activity, font=self.small, foreground=self.muted, wraplength=self.WRAP - 90)
        self.status.grid(row=1, column=0, sticky='w', pady=(6, 0))
        self.elapsed = ttk.Label(self.activity, font=self.small, foreground=self.muted)
        self.elapsed.grid(row=1, column=1, sticky='e', pady=(6, 0))

        actions = ttk.Frame(body)
        actions.grid(row=7, column=0, sticky='ew', pady=(18, 0))
        self.alternate = ttk.Button(actions, command=self.switch_mode)
        self.alternate.pack(side='left')
        self.primary = ttk.Button(actions, default='active', command=self.start)
        self.primary.pack(side='right')
        self.cancel_button = ttk.Button(actions, text='Cancel', command=self.controller.cancel)
        self.cancel_button.pack(side='right')
        self.again = ttk.Button(actions, default='active', command=self.start_over)
        self.again.pack(side='right')
        self.inputs += [self.alternate, self.source_button, self.primary]
        self.sides = {self.alternate: 'left', self.primary: 'right', self.cancel_button: 'right', self.again: 'right'}

        self.details_toggle = ttk.Checkbutton(body, text='Show details', variable=self.show_details,
                                              command=self._layout_details)
        self.details_toggle.grid(row=8, column=0, sticky='w', pady=(14, 0))
        self.details_frame = ttk.Frame(body)
        self.details_frame.grid(row=9, column=0, sticky='nsew', pady=(6, 0))
        self.details = ScrolledText(self.details_frame, height=12, width=60, wrap='word', state='disabled',
                                    font='TkFixedFont', borderwidth=0, highlightthickness=1)
        self.details.pack(fill='both', expand=True)
        self._layout_details()

        root.bind('<Return>', lambda _event: self.view() == 'welcome' and self.start())
        root.protocol('WM_DELETE_WINDOW', self.close)
        self.render()
        root.after(100, self.poll)

    def _draw_record(self, hole):
        """The center label indicates success or failure."""
        c = self.record
        c.create_oval(2, 2, 46, 46, fill='#1c1c1e', outline='')
        for radius in (19, 16, 13):
            c.create_oval(24 - radius, 24 - radius, 24 + radius, 24 + radius, outline='#38383a')
        c.create_arc(6, 6, 42, 42, start=90, extent=46, style='arc', outline='#8e8e93', width=2)
        self.label = c.create_oval(16, 16, 32, 32, fill='#f67839', outline='')
        c.create_oval(22, 22, 26, 26, fill=hole, outline='')

    def view(self):
        state = self.controller.state
        return 'welcome' if state in Controller.TERMINAL and self.dismissed else state

    def render(self):
        state, command = self.view(), self.command.get()
        operation = command if state == 'welcome' else self.operation or command
        key = (state, operation, command, self.path.get(), self.message)
        if key == self.shown:
            return
        if self.shown and self.shown[0] != state:
            # Unmapping a focused button does not stop Tk dispatching Space to it.
            self.root.focus_set()
        self.shown = key
        finished = state in Controller.TERMINAL and state != 'welcome'
        for widget in self.inputs:
            widget.configure(state='normal' if state == 'welcome' else 'disabled')
        self.again.configure(state='normal' if finished else 'disabled')
        self.cancel_button.configure(state='normal' if state in {'preparing', 'waiting'} else 'disabled')
        self.record.itemconfigure(self.label, fill=self.ACCENT.get(state, '#f67839'))
        headline, intro, lines, numbered = stage_text(state, operation, self.message)
        self.headline.configure(text=headline)
        self.subtitle.configure(text='SNOWSKY DISC  ·  About 20 minutes' if state == 'welcome' else 'SNOWSKY DISC')
        self.intro.configure(text=intro, font=self.strong if state == 'welcome' else '')
        self._visible(self.intro, show=bool(intro))
        for child in self.lines.winfo_children():
            child.destroy()
        for number, line in enumerate(lines, 1):
            row = self.ttk.Frame(self.lines)
            row.pack(fill='x', pady=1)
            self.ttk.Label(row, text=f'{number}.' if numbered else '•', width=2).pack(side='left', anchor='n')
            self.ttk.Label(row, text=line, wraplength=self.WRAP - 30, justify='left').pack(side='left', anchor='w')
        self._visible(self.lines, show=bool(lines))
        name, detail, switch = source_text(self.path.get())
        self.source_name.configure(text=name)
        self.source_detail.configure(text=detail)
        self.source_button.configure(text=switch)
        install = command == 'install'
        self.primary.configure(text='Continue' if install else 'Continue to Restore')
        self.alternate.configure(text='Restore Stock Firmware…' if install else 'Back to Install')
        finish_label = 'Back to Setup' if operation == DRIVER else 'Done'
        self.again.configure(text='Close' if state == 'restart' else finish_label if state == 'done' else 'Start Over')
        self._visible(self.welcome, self.alternate, self.primary, show=state == 'welcome')
        self._visible(self.details_toggle, show=state != 'welcome')
        self._visible(self.activity, show=state in self.BUSY)
        self._visible(self.cancel_button, show=state in {'preparing', 'waiting', 'cancelling'})
        self._visible(self.again, show=finished)
        if state in STATUS:
            self.status.configure(text=STATUS[state])
        self._fit_window()

    def _fit_window(self):
        # A manually resized window otherwise keeps the previous stage's height.
        self.root.update_idletasks()
        self.root.minsize(max(560, self.body.winfo_reqwidth()), self.body.winfo_reqheight())

    def _visible(self, *widgets, show):
        for widget in widgets:
            side = self.sides.get(widget)
            if side is None:
                widget.grid() if show else widget.grid_remove()
            elif show:
                widget.pack(side=side)
            else:
                widget.pack_forget()

    def _layout_details(self):
        if self.show_details.get():
            self.details_frame.grid()
            self.body.rowconfigure(9, weight=1)
        else:
            self.details_frame.grid_remove()
            self.body.rowconfigure(9, weight=0)
        self._fit_window()

    def open_details(self):
        self.show_details.set(True)
        self._layout_details()

    def switch_mode(self):
        if self.view() != 'welcome':
            return
        self.command.set('restore-stock' if self.command.get() == 'install' else 'install')
        self.render()

    def switch_source(self):
        if self.view() != 'welcome':
            return
        if self.path.get().strip():
            self.path.set('')
        else:
            self.choose()
        self.render()

    def choose(self):
        from tkinter import filedialog
        path = filedialog.askopenfilename(title='Choose official FiiO V2.57 firmware', filetypes=[('Firmware zip', '*.zip')])
        if path:
            self.path.set(path)

    def start(self):
        if self.view() != 'welcome':
            return
        from tkinter import messagebox
        raw = self.path.get().strip()
        path = Path(raw).expanduser() if raw else None
        try:
            self.controller.start(self.command.get(), path, path is None)
        except ValueError as error:
            messagebox.showerror(PRODUCT_NAME, str(error), parent=self.root)
            return
        self.operation = self.command.get()
        self.dismissed, self.started = False, time.monotonic()
        self.render()

    def setup_driver(self):
        if self.view() != 'welcome' or not WINDOWS:
            return
        from tkinter import messagebox
        try:
            self.controller.start_driver()
        except ValueError as error:
            messagebox.showerror(PRODUCT_NAME, str(error), parent=self.root)
            return
        self.operation = DRIVER
        self.dismissed, self.started = False, time.monotonic()
        self.render()

    def start_over(self):
        if self.view() not in Controller.TERMINAL or self.view() == 'welcome':
            return
        if self.view() == 'restart' or (self.view() == 'done' and self.operation != DRIVER):
            self.close()
            return
        self.show_details.set(False)
        self._layout_details()
        self.dismissed = True
        self.render()

    def log(self, text):
        self.details.configure(state='normal')
        self.details.insert('end', text + '\n')
        # Bounded UI transcript; upstream keeps its own flash evidence in state.
        if int(self.details.index('end-1c').split('.')[0]) > 300:
            self.details.delete('1.0', '100.0')
        self.details.see('end')
        self.details.configure(state='disabled')

    def poll(self):
        from tkinter import messagebox
        for _ in range(100):
            try:
                kind, data = self.controller.events.get_nowait()
            except queue.Empty:
                break
            if kind == 'state':
                self.message = data['message']
                self.log(self.message)
                self.bar.stop()
                if data['state'] not in Controller.TERMINAL:
                    self.bar.configure(mode='indeterminate')
                    self.bar.start()
                if data['state'] == 'failed':
                    self.open_details()
            elif kind == 'confirm':
                try:
                    title = 'Set up USB driver' if data.get('driver') else 'Confirm before flashing'
                    answer = messagebox.askokcancel(title, data['summary'],
                                                   default='cancel', icon='warning', parent=self.root)
                except Exception:
                    self.controller.resolve(False)
                    self.log('Could not show confirmation. The operation was declined.')
                else:
                    self.controller.resolve(answer)
            elif kind in {'phase', 'status'}:
                text = data.get('name', data.get('message', ''))
                self.render()
                self.status.configure(text=text)
                self.log(text)
            elif kind == 'progress' and data['total'] > 0:
                self.bar.stop()
                self.bar.configure(mode='determinate', value=100 * data['completed'] / data['total'])
            elif kind == 'indeterminate':
                self.bar.stop()
                if data['active']:
                    self.bar.configure(mode='indeterminate')
                    self.bar.start()
            elif kind in {'log', 'warning', 'error', 'ok'}:
                self.log(data.get('line', data.get('message', '')))
        self.render()
        state = self.controller.state
        if state not in Controller.TERMINAL and self.started:
            minutes, seconds = divmod(int(time.monotonic() - self.started), 60)
            self.elapsed.configure(text=f'{minutes}:{seconds:02d} elapsed')
        self.root.after(100, self.poll)

    def close(self):
        from tkinter import messagebox
        if self.controller.state not in Controller.TERMINAL or (
                self.controller.worker and self.controller.worker.is_alive()):
            messagebox.showwarning(PRODUCT_NAME, 'An operation is active. Keep the DISC connected. '
                                   'Cancel preparation / USB waiting or decline the flash confirmation, '
                                   'then wait for the operation to stop before closing.', parent=self.root)
            return
        self.root.destroy()


def main():
    import tkinter as tk
    root = tk.Tk()
    app = App(root)
    if sys.argv[1:] == ['--self-check']:
        # Safe frozen-app smoke check: no controller start, USB probe or tools run.
        from diskos_installer.service import require_firmware_dependencies
        require_firmware_dependencies()
        cli.recipe.component_manifest(cli.ROOT)
        for name in ('usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin'):
            path = cli.recipe.bundle.native(name)
            if not Path(path).is_file() or not cli.recipe.bundle.is_vendored(path):
                raise ValueError('Missing tool: ' + name)
        if platform_probe._bundled_libusb_backend() is None:
            raise ValueError('Bundled libusb cannot load')
        root.update()
        root.destroy()
        return 0
    root.mainloop()
    return 0


if __name__ == '__main__':
    sys.exit(main())
