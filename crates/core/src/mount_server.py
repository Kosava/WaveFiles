"""Run GTK's authentication UI outside the Slint process. Only the URI goes in
and the mounted local path comes out. GVfs owns all credential handling."""
import sys

try:
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gio, GLib, Gtk
except (ImportError, ValueError):
    sys.exit("GTK_UNAVAILABLE")


def mount(uri):
    if not Gtk.init_check(None)[0]:
        sys.exit("GTK_UNAVAILABLE")
    target = Gio.File.new_for_uri(uri)
    operation = Gtk.MountOperation.new(None)
    loop = GLib.MainLoop()
    errors = []

    def complete(file, result, *_):
        try:
            file.mount_enclosing_volume_finish(result)
        except GLib.Error as error:
            if not error.matches(Gio.io_error_quark(), Gio.IOErrorEnum.ALREADY_MOUNTED):
                errors.append(error.message)
        finally:
            loop.quit()

    target.mount_enclosing_volume(Gio.MountMountFlags.NONE, operation, None, complete)
    loop.run()
    if errors:
        sys.exit(errors[0])
    path = target.get_path()
    if not path:
        sys.exit("No local GVfs path. Check gvfs-fuse.")
    sys.stdout.write(path)


if __name__ == "__main__":
    mount(sys.argv[1])
