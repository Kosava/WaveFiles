"""Offline checks of the GTK/GIO bridge. No network, display or keyring needed."""
import contextlib
import io
import runpy
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

mount = runpy.run_path(str(Path(__file__).parents[1] / "src/mount_server.py"))["mount"]
gio = mount.__globals__["Gio"]
glib = mount.__globals__["GLib"]


class MountServer(unittest.TestCase):
    def run_mount(self, error=None, path="/run/user/1000/gvfs/share/docs"):
        uri = "smb://nas/share/docs"
        target = Mock()
        target.get_path.return_value = path
        if error is not None:
            target.mount_enclosing_volume_finish.side_effect = glib.Error.new_literal(
                gio.io_error_quark(), "Mount failed", error
            )
        operation = object()

        def start(flags, op, cancel, callback):
            self.assertIs(op, operation)
            glib.idle_add(callback, target, object())

        target.mount_enclosing_volume.side_effect = start
        gtk = SimpleNamespace(init_check=lambda _: (True, []),
                              MountOperation=SimpleNamespace(new=lambda _: operation))
        files = Mock()
        files.new_for_uri.return_value = target
        out = io.StringIO()
        with patch.dict(mount.__globals__, Gtk=gtk), patch.object(gio, "File", files), contextlib.redirect_stdout(out):
            mount(uri)
        files.new_for_uri.assert_called_once_with(uri)
        self.assertEqual(out.getvalue(), path)

    def test_folder(self):
        self.run_mount()

    def test_existing_mount(self):
        self.run_mount(gio.IOErrorEnum.ALREADY_MOUNTED)

    def test_cancelled(self):
        with self.assertRaisesRegex(SystemExit, "Mount failed"):
            self.run_mount(gio.IOErrorEnum.CANCELLED)

    def test_missing_fuse_path(self):
        with self.assertRaisesRegex(SystemExit, "gvfs-fuse"):
            self.run_mount(path=None)


if __name__ == "__main__":
    unittest.main()
