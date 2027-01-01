# Security

## Reporting a vulnerability

Please report it privately, not as a public issue: on GitHub, open this
repository's **Security and quality** tab and choose **Report a
vulnerability**, or go straight to
<https://github.com/ylabonte/deinklang/security/advisories/new>. Only you and
the maintainer can see the report.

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
on Windows part of it runs inside the audio engine. So these matter most:

* the places where Deinklang takes something from other programs on the
  machine:
  * On Linux, the socket of the service,
    `$XDG_RUNTIME_DIR/deinklang/service.sock`, which is for the programs of
    the same user and nobody else: the directory and the socket admit only
    that user, the runtime directory above them has to be that user's alone,
    and each end of a connection checks that the other is a process of the
    same user. Through it a program can do what the window can: change the
    settings, switch the processing off, choose the microphone, read the
    levels and the spectrum display, and end the service. It gets no audio.
    Nothing that arrives is trusted: a line that is too long or is not the
    protocol ends that connection and no other, numbers are brought within
    their limits before they reach the chain, and a client that does not read
    is let go of, not waited for. What counts is getting more out of it than
    that: reaching it as another user, crashing or stalling the service or the
    sound, settings beyond their limits, a file written somewhere else than
    the configuration file, or audio. Keeping others out of it does not count,
    see below.
  * On Windows, the shared memory block between the effect and the tools:
    every user logged on to the machine can write it and so change the
    settings, or keep others from changing them by writing without a pause,
    and can read numbers about the sound: with every block of audio (usually
    100 times a second, and more often where Windows works with shorter
    blocks) how loud the microphone is before and after the processing, how
    likely it is that somebody speaks, and how much each stage turns down or
    up. No audio is in it. While the audio engine has not opened the block's
    file yet, a user can also hold up the start of a recording (about ten
    seconds in a trial, and 50 seconds in the worst try together with a
    damaged file) or leave a recording unprocessed. All of that is by design,
    and nothing read from it is trusted. What counts is getting more out of it
    than that: crashing or taking over the audio engine, settings beyond their
    limits, or audio that reaches somebody it was not meant for. The registry
    values the setup writes and the directory it keeps its backup in are
    different: only administrators should be able to change those. The setup
    writes what the backup says into the registry, but only into the values an
    installation changes and those Windows keeps of a microphone's formats, and
    of the latter only the ones that are missing.
  * On Windows later, a named pipe at which the service will listen,
    `\\.\pipe\deinklang-` and the user's identifier (SID). No program opens it
    yet, but the code is there and tested
    (`crates/deinklang-service/src/host/windows.rs`), and it is to promise what
    the socket does: Windows lets only that user open it, nobody through the
    network and no program below the ordinary integrity level, whatever it asks
    for. The service listens only at a pipe with exactly the owner, the access
    list and the integrity level it gives one itself, and a client says nothing
    before it has seen that all three are so. Three things differ from Linux.
    The service leaves it to that access list to keep others out and does not
    ask once more who a client is. And the names of pipes are common to all
    users of the machine, so while no service runs another user, or a program
    below the ordinary level, can take this one. That keeps the service from
    starting for as long as they hold it, and gets them nothing else: a client
    that reaches such a pipe treats it as a stranger. If the pipe is busy, a
    client cannot look at it and takes it for one that is left over, so it
    reports that no service runs, or starts one, which then refuses the pipe.
    And the file whose lock makes a service the only one,
    `%LOCALAPPDATA%\deinklang\service.lock`, can be read by the user's programs
    below the ordinary level, which is enough to lock it or to shut others out
    of it. While no service runs, such a program can do that as well, and that
    too keeps the service from starting for as long as it goes on and gets the
    program nothing else: there is nothing in the file. The lock is in use
    already: until there is a service the window takes it, and whoever holds it
    keeps the window from opening, which then says that Deinklang is open;
* memory safety of the Windows effect, which Windows loads into its audio
  engine, and of everything else that uses `unsafe`;
* the Windows setup tool, which runs with administrator rights: what it
  writes, what it trusts when it runs again, and what it leaves behind. The
  window, a program with ordinary rights, starts it, and Windows asks the user
  before it gives it more. It then takes the identifier of a microphone and a
  few switches, and no path, and everybody may read how far it is
  (`%ProgramData%\Deinklang\progress.toml`). The window reads that file and
  the setup's backup to know what is installed, records from the microphone
  named in the backup for its displays, and writes its settings into the
  shared block in the same directory. Before the first installation every user
  can create that directory. So the window believes neither file, and does not
  open the block, unless both the directory and the file belong to the
  administrators or the system and are no links: a way around that is a
  vulnerability. If something else is there, the window says that the
  installation cannot be read, and the setup refuses to work: another user can
  keep Deinklang from being set up that way, until an administrator removes
  what is there. What this check does not see: it goes by the owner, not by
  who else may write. A directory that belongs to the administrators but lets
  others write files of theirs into it, or change those that are there, is
  accepted until the setup has run once and has set its own access list. How
  anybody gets such a directory to that place without administrator rights is
  not known, and would be a vulnerability;
* files the program reads: a recording given to `deinklang process` or a
  configuration file that makes it crash, hang or do worse;
* the way the project is built: the workflows in `.github/workflows` and the
  dependencies.

Not a vulnerability in Deinklang: that the programs of a user can record the
processed voice from Deinklang's microphone, which is what it is for; that
they can change the settings of that user's service and end it; that they
can keep that user's windows and `deinklang quit` out of the service by
holding every connection it takes (sixteen clients, and eight more that
have not said hello yet), while the service and the sound go on, whoever
is kept out is told that it takes no more connections, and a signal
still ends it: the programs of one user are not protected from each
other, and that is not a boundary Deinklang defends; that
every user logged on to a Windows machine can change the effect's settings,
keep others from changing them (`mode` then says that it did not get through,
and `install` stops and puts back what was there before it, if it can),
and read the level of the microphone while the effect runs;
that installing the Windows effect needs administrator rights; that Windows
may refuse to load it because it is not signed; and that `install
--allow-unsigned`, when asked for, takes the audio engine out of its
protected environment, as the README describes.

## What the project does on its own

Every pull request is checked against the RustSec advisory database
(`cargo deny`). GitHub's code scanning analyses the workflows, the Python
script and the Rust code as it is built on Linux; the parts that exist only
on Windows are not covered by it. Dependabot proposes updates and raises
fixes for known vulnerabilities in crates without the usual wait, and GitHub
refuses pushes in which it recognises a secret.
