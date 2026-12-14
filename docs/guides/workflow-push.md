# A workflow change, pushed from your machine

An env pushes with its own GitHub credential, which can't change workflows. A GitHub App's token
never gets the Workflows permission, and a token you give the env should lack it too
([why](../../SECURITY.md#github)). So GitHub refuses a push whose commits change
`.github/workflows/`. A branch like that goes out through you instead: the env asks, you read
what it changes, and umpio pushes it with your git.

## In the env

Commit on a branch, on top of the remote's branch if the remote has one, then make the request
from the repository's folder:

```sh
sandbox request --push ci-cache --reason "cache yarn in CI" --wait
```

Without a branch name, the request is for the current branch. An agent makes the request itself,
because its briefing tells it how.

## On your machine

The request appears in `umpio requests`, in `umpio ui` and as a notification. Approving it
brings the commits to this machine and shows them as git reads them here, not as the env
describes them. You see every commit and file, and the whole diff under `.github/`.

```console
$ umpio approve -e web 4
```

Read that diff as code the sandbox wrote, because once it is pushed, CI runs it with CI's
secrets. A yes pushes exactly that commit to that branch, with your git, to the remote named in
the env's config. The push is never forced and carries no tags, and it never goes to a protected
branch or to the remote's default branch. `umpio ui` shows the same review, with a "Push from
this machine" button.

A push from your machine needs two things:

- The remote is on GitHub. It is either the env's clone URL or the `origin` of the folder the
  env was copied from.
- Your git can change workflows on that remote, either over SSH or with a token that has the
  `workflow` scope.

## When it doesn't push

`umpio approve` says why the push can't go, and prints the `umpio reject --note` command that
tells the env:

- When the branch has moved on in the env, the env asks again.
- When the remote's branch has commits that the env's branch lacks, the env rebases and asks
  again.
- When the branch is protected or is the remote's default, the env picks another.

A push that fails for any other reason stays pending, and `umpio approve` tries again.
