#!/bin/sh
# GNOME offers to run this when the Thufur Tools image is inserted; the
# installer beside it asks for an administrator itself.
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec /bin/sh "$here/install.sh"
