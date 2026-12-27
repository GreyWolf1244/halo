#!/usr/bin/env python3
"""A real GTK 3 text field for halo-bench e2e (Linux, X11).

Prints "ready", then "len N" on every change of its text, with N the number
of characters in it. Commands on stdin: focus (-> "focused"), clear
(-> "cleared"), dump (-> "text <json string>").
"""
import json, sys
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, GLib

win = Gtk.Window(title='Halo e2e field')
win.set_default_size(900, 500)
win.move(60, 60)
tv = Gtk.TextView()
tv.set_wrap_mode(Gtk.WrapMode.WORD)
sw = Gtk.ScrolledWindow()
sw.add(tv)
win.add(sw)
buf = tv.get_buffer()
quiet = [False]


def out(s):
    sys.stdout.write(s + '\n')
    sys.stdout.flush()


def changed(b):
    if not quiet[0]:
        out('len %d' % b.get_char_count())


buf.connect('changed', changed)


def cmd(src, cond):
    line = sys.stdin.readline()
    if not line:
        Gtk.main_quit()
        return False
    c = line.strip()
    if c == 'clear':
        quiet[0] = True
        buf.set_text('')
        quiet[0] = False
        out('cleared')
    elif c == 'dump':
        out('text ' + json.dumps(buf.get_text(buf.get_start_iter(), buf.get_end_iter(), True)))
    elif c == 'focus':
        win.present()
        tv.grab_focus()
        out('focused')
    return True


GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, cmd)
win.connect('destroy', Gtk.main_quit)
win.show_all()
tv.grab_focus()
out('ready')
Gtk.main()
