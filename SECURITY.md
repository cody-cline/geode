# Reporting a security problem

Please don't open a public issue for a security hole. Everybody would see it
before there is a fix.

[Report it privately](https://github.com/cody-cline/geode/security/advisories/new)
instead. You need a GitHub account, and only the people who run Geode can read
what you send. The same form is under **Security → Report a vulnerability** on
the project's page.

It helps to say:

- which version of Geode, and which system it runs on
- what somebody could do with it
- how to make it happen, as short as you can make it

Take any passwords, share codes and sign-in tokens out of logs before you send
them.

## Which versions get fixes

Only the newest one. Please check that the problem is still there in it.

## What counts

Anything that lets somebody do what they were never given permission to do. For
example:

- reaching files, or running programs, on a computer that is sharing a server
  or running `geoded`
- getting out of the sandbox that Geode puts a server or a game in
- getting hold of a Minecraft sign-in, a share code or a host's token
- having Geode install something other than what it said it would

A mod that does something bad is best reported to the site it came from, so that
it is taken down for everybody. If it got past something Geode should have
stopped, report it here as well.
