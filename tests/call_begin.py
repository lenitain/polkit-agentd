#!/usr/bin/env python3
"""Call BeginAuthentication on a test daemon over a private bus."""

import sys

from gi.repository import Gio, GLib


def main():
    address, destination = sys.argv[1], sys.argv[2]
    connection = Gio.DBusConnection.new_for_address_sync(
        address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    arguments = GLib.Variant(
        "(sssa{ss}sa(sa{sv}))",
        (
            "org.freedesktop.policykit.exec",
            "Authentication is required",
            "",
            {},
            "cookie-1",
            [("unix-user", {"uid": GLib.Variant("u", 1000)})],
        ),
    )
    try:
        result = connection.call_sync(
            destination,
            "/org/polkit/Agent",
            "org.freedesktop.PolicyKit1.AuthenticationAgent",
            "BeginAuthentication",
            arguments,
            None,
            Gio.DBusCallFlags.NONE,
            -1,
            None,
        )
        print("BeginAuthentication returned", result.print_(True))
    except GLib.Error as error:
        print("BeginAuthentication failed:", error.message)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
