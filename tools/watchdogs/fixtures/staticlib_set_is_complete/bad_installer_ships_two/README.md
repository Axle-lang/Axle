# `bad_installer_ships_two`

An installer manifest that lays down two of the four archives. It must be
rejected: no CI job installs a package and compiles with it, so this reaches
users as a toolchain whose first `axle build` fails at `RuntimeLibNotFound`,
and nothing upstream of the user goes red. Scanning only `*.yml` missed it.
