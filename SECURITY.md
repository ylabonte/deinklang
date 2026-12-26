# Security

## Reporting a vulnerability

Please report it privately, not as a public issue: on GitHub, open this
repository's **Security** tab and choose **Report a vulnerability**, or go
straight to <https://github.com/ylabonte/deinklang/security/advisories/new>.
The report is visible to the maintainer only.

What helps: what you did and what happened, the version or commit, the
operating system, and whether anybody else knows about it yet.

## What to expect

Deinklang is maintained in spare time. Reports are read and answered as soon
as time allows. A confirmed problem is fixed on `main`, and published as a
security advisory of this repository once the fix is out, with credit to
whoever reported it unless they would rather not be named.

## Which versions get fixes

There is no release yet, so fixes go to `main`. Once there are releases, the
latest one gets them.

## What is of particular interest

Deinklang sits between a microphone and the programs that record from it, and
on Windows part of it runs inside the audio service. So these matter most:

* anything that lets another user or another program on the same machine
  listen to the microphone through Deinklang, feed it a signal, or change its
  settings: on Windows the shared memory block between the effect and the
  tools, the registry values the setup writes, and the directory it keeps its
  backup in;
* memory safety of the Windows effect, which Windows loads into its audio
  engine, and of everything else that uses `unsafe`;
* the Windows setup tool, which runs with administrator rights: what it
  writes, what it trusts when it runs again, and what it leaves behind;
* files the program reads: a recording given to `deinklang process` or a
  configuration file that makes it crash, hang or do worse;
* the way the project is built: the workflows in `.github/workflows` and the
  dependencies.

Not a vulnerability in Deinklang: that installing the Windows effect needs
administrator rights, and that Windows may refuse to load it because it is
not signed.

## What the project does on its own

Every pull request is checked against the RustSec advisory database
(`cargo deny`), GitHub's code scanning analyses the Rust code, the scripts
and the workflows, Dependabot proposes updates and raises fixes for known
vulnerabilities without the usual wait, and pushes that contain secrets are
refused.
