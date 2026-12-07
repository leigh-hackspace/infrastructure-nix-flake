# DATA — attrset of the *host* keys a box must have pinned before any ssh it runs can
# succeed: the network's own machines, plus GitHub.  Read by `import` from
# `./ssh-hop.nix` and handed to `programs.ssh.knownHosts`.
#
# Why a table of host keys is in the flake at all: the ssh that most needs it is the ssh a
# *job* runs — no terminal, no operator `known_hosts`, and on this network root's ssh and
# the operator's are different files (AGENTS.md rules 25 and 32).  It came in through the
# remote-build hop, and it outlived that hop: the daemon still runs as root with HOME
# `/root`, and root's ssh and the operator's are different files here.  The operator's
# `~leigh-admin/.ssh/known_hosts` — the file that makes a manual
# `ssh -i ~/.ssh/agent-hop-key 10.3.1.32` work — is invisible to a root ssh, so a job whose
# root shell has never ssh'ed to a peer dies seconds
# in with `Host key verification failed` while every manual hop succeeds
# (`Failed to find a machine for remote build!` was the same fault with the builder still
# in the picture).  `programs.ssh.knownHosts` writes
# `/etc/ssh/ssh_known_hosts`, which *every* ssh reads through the
# `GlobalKnownHostsFile` line NixOS puts in `/etc/ssh/ssh_config`, so the hop
# depends on a store-pinned table rather than on whichever root shells happen to
# have visited the builder (which is exactly the state services1 is in today: its
# `/root/.ssh/known_hosts` is hand-made and no deploy can reproduce it).  Worth
# knowing before you try to point one ssh at another file: OpenSSH 10.5 has
# dropped `KnownHostsFile` as a `-o` option altogether, so `-o KnownHostsFile=…`
# is a hard error and the generated config file is the only lever.
#
# Pinned, on purpose: a machine that regenerates its host keys (a reinstall, a key
# rotation) now *fails* the hop until these lines are regenerated, so accepting a
# re-installed box is a deliberate edit rather than `StrictHostKeyChecking=accept-new`
# re-trusting whatever answers an address — and the router's own keys are pinned for
# the same reason.  Regenerate with
# `just known-hosts`, paste, deploy; keep all two key types per machine (a box
# offering only one still has to be recognised by the type it presents).
#
# GitHub is in this table for the same reason, and the reason it *had* to be is the
# reason it was missing until 2026-11-23: a box's own bare `git pull origin` died at
# `Host key verification failed` before it ever asked GitHub, because the only thing
# that had ever accepted github.com was whichever `~/.ssh/known_hosts` someone had
# ssh'ed from by hand — the mutable half this file exists to replace, and one a
# reinstall loses silently.  Pinning github.com makes the *host* half of that hop
# identical on every box, so the only remaining failure is the *identity* half, which
# is per box by construction: a box reaches GitHub only if it holds a credential of
# its own (`machines/services3/README.md` is the worked example — a per-box `~/.ssh/id_ed25519`
# registered as a repo-scoped deploy key — and `docs/follow-ups.md` keeps the boxes that
# still have none).  Regenerate with `just github-host-keys`, which prints the scanned
# lines and GitHub's own published list, and paste only where the two agree (the
# cross-check this file's services3 entry applies to a scanned *machine* key, from the
# other side).  Only `github.com` is here: nix's `github:` flake inputs and `gh api`
# go over HTTPS (curl, not ssh), and nothing on this network ssh'es to `api.github.com`.
let
  HOSTS = import ./hosts.nix;
in {
  "router-rsa" = {
    hostNames = [HOSTS.router];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQDolwIGnLdCI8U9wHxiKxxJBxBRdsSTyDBc9rjSUl2wwUVB3C8tGcmCxKTQGciB9pt9Zl70dgG2QsoNUl2uNXkIfN4tTory1HJsq3jaJVMEwuuw9B/g7iLH3UXrvQLYScsz01pwWZqbdtuyxklitgG1OcW7JTJ8BZbBFcZEyi/FXwlF8JlsyU7iY24c2PgAJpX0n7fXExm82dFMy7A0aejlc7vrDrHcHixSbRN5QpWfXtrWaZYvFJkvf2x+EvT36RgxKmorKtpeSqvC5eksCRBaaIanafr9gv3WsSc8IFvItuVusFK2IsyyO8TQhVjZ9KqZ5973DWhF3rLMCU7vbR2+sPTuJNURrv8mSl4K0ivKJxyDD5mCnFIbY9pwXSeqO7NogMU5qovB4O5aTBLopAdUxEg8Bzh7nAHzIxPM1mUduYl504ZAgEkGOrLg02CCssq5TIiul8Zmwr9bcqOYadfwGguMuZfp/d6nwxbhdE00QHYquKTLSBVdz4OPbsHOSq4DyGtwDsv55psGDdAp619ThFWK1kbFF2AZ0lf7FwNKPad8d178CL0VnJF8rgJGXdDXPDW6QK07P/tJTjj+9Lp6aejXeICAq8CwJMlILTBfoZ4MQTK867EjBXXIwrc5Semwvzm2k2xxo/M+F1P3MtXw5mFM+EsX1VBMkePWrPRltw==";
  };
  "router-ed25519" = {
    hostNames = [HOSTS.router];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGJtLDxvMHNXZqciSHB2KsBqsaO4iyp0yo6t9LEp9u5S";
  };
  "services1-rsa" = {
    hostNames = [HOSTS.services1];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQC4agk7ufrgg+mYTXpnXC4LSbonM+KtJ0hfjLBQnNMIBi3xzHJtdbVyTV58Ygo3i2t156wRFfrfedcUByom9YyuGLb1IjC78eMl88GK7yyY54/wQe+OpRTTq6I6iaL70frADYtnyuLzALQVmnjs09OBAmjYVnMa1w0O3qmnpI2INN0cG1H73yzo6KXdx4fzm5dT+PhUgNXQ4Svu51041OX0WGWQc+T6VaVI+RyMvOtvJjb/v+SGyfHffLlcq15uo1SIod4QabP+V5kyHhT9WBFnb2ZoI5y9va/zFlZjUTOooEEsXWcvxV1+LufOK+/0RiQbMRTcmN5xdVYgN/Dabt4Ui4IRe819TUxAtRawD7krTwQEic7dPcpYu4ZedaPCiJKZza+KUTCm0g0btGJNw98JORkbqIjFFL5RiA+ck3HdsZxg5n4czgo7YnnaG7B3vXT7Sr4YrRB3Aj2kENc6jT1ggFpf/q3ArZ3BmrbyClggsAYU4fTR+AL2fpwxG9Dpm+TSV14JOpsK4FBTq4BTizcYgGn5zCjpPRgQvzadfoSrxD0d1Mhdzb4HcBC8A91wA2sokdYUSeJL/2y9zxc2rBCxNe2F5gfNNl/OpAYg9vnCych6OgcRIe5BheXA6054Q7i3hq+roczmg/40vbAJ6lUm0mVPXkTfxefAynmyXnTe5Q==";
  };
  "services1-ed25519" = {
    hostNames = [HOSTS.services1];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAmKZ71T12NH4I+T9XI9TFUqFxtyt0LYZmEmMj4ioSQT";
  };
  # services1's post-quantum key, pinned 2026-12-07.  OpenSSH 10.6 on this box offers
  # `ssh-mldsa44-ed25519` alongside rsa and ed25519, and `just known-hosts` scans only
  # `-t rsa,ed25519` — so the PQ key was never in the rendered file and every ssh to
  # services1 died with `Host key verification failed` even though the operator's
  # `~/.ssh/known_hosts` already carried it.  The bytes below are the line the scan and
  # the operator file agree on; re-verify after any reinstall with a scan that includes
  # `-t mldsa44`, not the recipe's two types alone.
  "services1-mldsa44" = {
    hostNames = [HOSTS.services1];
    publicKey = "ssh-mldsa44-ed25519 AAAAE3NzaC1tbGRzYTQ0LWVkMjU1MTkAAAVA0yx1cnIKtrJrRr2imbtYrcwx3bKmLEGyB2G0XzQJyBy5+Cz89I/UbEFG0Ftb9UITLY8juaft/DuJ5VY+eRADqlhagyk84U0WVGbpiLIxCQnhwjIXSpzSsTCEFDl2/dYe8Y2Si22dnLB5v2jloCoy+IXVM0HDGXc/01ddXRAbu0WBMuuDNXVdckoeS6+LKIBqjHvDmXURJExt99ynkypH1nAbWi4kHsf3i9gQIv9ux276Unt0MVeNCuc0w2SlExxSORlBCOWfmCb4ljv7Wsyu8SwWD6LBqnczUw3AgJycnr0c3bLpyDib+bb0NSVtUWehkHz/5C8B+gGavJMwugip/WO69O1nqIYoRKDVhPuquD3euS8Edb21vuYRylq8UyJ55E2GJJ91KRpGfFRBeF/EPcnlAm+EnmogVsxvmfkwXQ6jhBECxchTZ20qok+a9d2cRPEW11SDy5QNajUKNGINHxG2MIepgxokxSqxCR6a8ch8jRSUncAcH7VCV6xy0VY/wkVx7XiDMqeIFvus0XJjEg3ijbqbo3GOSCvI9bE70w0gpMWt2hfJCEkd5r+LlwDcheplwOyf3+wny925OOgL5K70WcjwKsh/T1BlaG9UhiMBBIv3N3Y48wBH1qevxgHEhArTlaGyAp3Pxvp4WeQ5E+dio2RT8cWIr6TcacPVfis/qhFTfNfpws4NtNRPy1kUfmFhKaDP4WD/up5UC69PIXoPrw28gbElzKMoEdNJN1AsGdBiEYjyeLHnQ+zIwsW83oLtYv+pNSvOiEUL8a2ntzRjGdpOLt/o8Mw+KinHb+8KUZaA9vpBlZy1V9y6YCYY9Ua8WOxfIW3cDjW1ck1Cl7aUNhBHL5BUbW3zRkQQeOtkA4gkocoRxeUNaup09dkagVk1iSIX25u9GkDcIgfAoLMbB+A4nMnMIBbk6shGoAp5jOUvhClwI6/QOyc7inv356jsMTzbwa9Bvc6F5Ps/3byF3+9miJKNyJEmL654T4IeDeoFJNRbpPqBuTPidF/FwsEc1+597CFRGjhSiElO8FSioYpq0fCovaL3IZkm6uogBfDGO2v+TFRVDIbFG6yJ6kf0V3/y3eN1XCb4sptfnyjQadzwlspklDnAmfVXKBVaUZ1UAx9UWPo0mXVG0zPzuAfSFEPG3iaqyftAKdkllEaboAVHMfCiDa/Yrwwnt4N9lRyvOo88Vgt/Zn5mXuAGwxqE12tSgR0Mx0JrvHYrCg9+GSnN0Wfu3zTX1OIvAxgM3yLlY6eD+qlBzovypgnTRkVPAzKaN+QtxSgYmt7AvEeUiJ0vu1vjfqoe6+nArrANtZ/erlUvozwN2b1kM8KsQXubz0KHGfsibYJznWRyouXLiF4aCLYlvBWoqIBIw+t+jMHKavR3kcg6efCeR4Oo13Je2dwIiEcpuj6LmdL6AIXn6JnqkQLKjKBG62eV/bTuMW69Rhfuh/8qRJvzMMjW40DKgp/0f1KX3AlxsOy9HZlO75JMFC8s9+YosvTT5S9tndf+hfNEr+dbf01aNNANq25AxlUbsPsHFl90jMuYKvvH/jdAPuZCrudTywHAycKTIqTAFzTWn/DjwaZ+XRLNiSdA37wNL0jkkOnN3JbBvxg5iEkKEZ/lhTLbQHtVVUv742Lcu+zuIHsRYEI7jY/qvOR+xVR+CAsXhzu4tfWf45gMq1HM/ysqTx9Izou8qhWUg4sEmT9Sam9YuRntGwhKUv/Ftu88DJDPeOYGUZ+Jlu7NudH3b3HYgfml1l7P8dK8RumTn1m7+fIWIV1eDFMC";
  };
  "services2-rsa" = {
    hostNames = [HOSTS.services2];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQDb4AWexoTQPcwAXG5amoG4AeBfSiz3IduOQx4GAfV/ddbp4hpZFrD0qSD1nIsAVtdep7kdkfvCkHYl4AI26wjVVJlRNmDKS5TiWyJ4EmOcdbuid4nQex45S6D0leRcoI/JdutMAntHeTRBHYVlX1ZyffYsj1uwLCEyGN6ueQitwXuaUtrMKkK2DNNIC5CElBVTqc67Uf+ri5OYq9YPO2EFqURTzjhYw8ACtep20EZvA44QlMZuHM2mDmFc8d7uFl7yQvOm17nnTfK0WgYuqTlVZdwn0rT85pv0T91NcrryNYSObZ7y6kl+BGI2v5CKNVwF5h6KQCruIDIk9VVXH+2Jre+RzNhrjdiXKBQigI37yzQ+uYSX3i3wmEs2sJ0p7OjDaoz8ipuSnvHa41uo612coGu1SXPQaWFoM0hBXAg3nPR+SrT5yfv7b3GBGatFtYQFRPvSCh/cOGeJYeilyLshLGzXXjgmNPvV/EnL6b7twHZaEr5LT0bHNbrhg1aeChcOJ6uRf9wKQaBMCkNR0N9vb760gy9s7HJXwkFl54UVix/nzEipXlyIzND2yg4hvgH8eDdBHK1GGCP5vBJpbHbJZiX//kcDqp1yQ3+lNAJ1XcQLQM9Bg/m7sDFtEwdiG4jC28dsnl4r8AHVZuHTR6kTWgO45rRzL+DK43KNJw2rqw==";
  };
  "services2-ed25519" = {
    hostNames = [HOSTS.services2];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAICw1DA6most5SuQgeSajkpQXpWIhcKGIYdN00PWpK0xl";
  };
  # services3, scanned 2026-11-11 with `just known-hosts` and cross-checked against
  # `/etc/ssh/ssh_host_*.pub` on the box itself (`sudo cat`, hashes agree), because a
  # pinned key copied from a scan alone is exactly the thing this file exists to avoid.
  # Their comment field still reads `root@hp-z240-xeon-1240v6-nixos` — the name the
  # box had when these keys were generated in Aug 2025, three renames ago.  A comment is
  # not an identity; the bytes are the identity, and they are unchanged by the box being
  # renamed to services3, which is why the hop works before and after the first switch.
  "services3-rsa" = {
    hostNames = [HOSTS.services3];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQC0BfNrOnoOrrrWSrWcsRhzmUMd2B620VeB9wxppvPBjZr8c64oKMOVo0PQsf5fagO6WCmoDVPamkUPSdJkLye2sZ3Bj8lQYK63Srr/tL6uGam6gBRD5VV1tV0KDfrimesJQ4zuf4fAyJXc5CYzpaq3LfRsCnOMwKqzLn6J0QWqa3/RyJ4BJTfz+R9Zlk8CZ3s/bd+ZnCy544m3FYSfVU3jZ3Ver+k3CQG6y8aaDqmlcH59MgjY52YylXeDcVI+jF0dOZeWCzqCsWa3eRNtHZhrQETi3qpwG2KAky4aauuYOuJJF/6AByn5LPcJExPaSGz2wHe0GN7G0gQFMd1FNTkRZL2zvTuYeCM2TXoygd927SSUHA9+aV1Jq+5cGZW+vUj9t9tldMNMJTFN0TGthUP72m9YmtWcoMi1BBqgaW/MlgwhAIHjyu0VszHuWmO50rMPJeCe4hFFnR4ICYmbGPc3wNfCFt8GbUY1Lc4+FiNmM39jJXn4U5fWWrsnAqNG+ZAsMyrPjaqU0+RcGHRjTRypzQjTYHxWFvHN8QJG21GitxoeUOQL+t1CIDcnbW0G24bLrkrFeF1c66MlxKVNwNwYQH0+2V1WdXpvXSIepU00xGuEMpureYsgCY4YUUKRxIDpRwJwbQx3o19dLruESph3tBgA1lzVZ9kZgYbsYsTo5w==";
  };
  "services3-ed25519" = {
    hostNames = [HOSTS.services3];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAICEUwlnQnO5m1rTpxH/VKCXL9VoaROvBRY4eQvwHyACO";
  };
  # services4, adopted 2026-12-03.  Scanned from services1 with
  # `ssh-keyscan -T 5 -t rsa,ed25519 10.3.1.191` — the address the box was answering on at
  # the time, since it arrived on a dynamic lease and `10.3.1.23` was silent — and
  # cross-checked, byte for byte, against `sudo cat /etc/ssh/ssh_host_{ed25519,rsa}_key.pub`
  # on the box itself, which is the rule the services3 entry above states: a pinned key from
  # a scan alone is the thing this table exists to avoid.  They are the box's own keys, dated
  # `Dec 2 22:46` by the installer's first boot, and nothing in this flake declares
  # `services.openssh.hostKeys`, so the switch that renames the box leaves them alone.
  #
  # **These bytes were read at `.191` and are pinned to `.23`.** That is deliberate — the
  # table keys on `common/hosts.nix`, so the pin has to be right for the address every other
  # box will dial — and it means the pin is unverified against the address it names until the
  # box takes its reservation.  Re-verify after that deploy with `just known-hosts`, which
  # must print these same two bytes at `10.3.1.23`; a mismatch after the move means something
  # else answers `.23`, which is the fault the `ip neigh … INCOMPLETE` reading in
  # `common/hosts.nix` was taken to rule out before the address was claimed.
  "services4-rsa" = {
    hostNames = [HOSTS.services4];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQDPno7Q/kzKbSTKHgnH6LasjS2+gsehwd/ZCpsscjID+wIafRxihAJ5JElLb+ducmzK1jUuMdCiJmRz2qRgbFqU2iCMn6wYvlMoKndM6Xh57YZXrTS3O9FsGhTQ9dqVv5KHxSnZ4kez0xH+AOxOz8ZecsospZrKnqdIqabnrcIqR2rB+tbkEcuh0PxzDYHIeESmA0Uj2zNJVsFPiA3AzbWrfCYolQ8sc2gRoDi9gSO9O+OadJ7iaNMmrNdLtklnfHvRc9xK356SqhfOgY4H5QHfi0epeWyTMbHamm65IkW2o8wZGWmqh4GhWxTsbcm/2hvztZzvU3MPub1Ldc4xEJ7yd+VGLXsKP2VcPsw/62hbTqtyNtCKyTltc0R/2Hw8geidcFdVjoE2kSnianfr0LWhXCkUedPHKEZFvksG1sWMIWi652KkUbZ5Dt+oEWfUZRVH41240DJmEeiKOXE7rtUJiod2aIIYVl997fjLTCVMAmtDejJsPyKF2ypC6akyQnix8pMN7myXU7M3GValW2eC3L2TpaAsU/UC/g4+jglBTOqJd9Nzo1Qsy0mYeN+cc3NydySWSx0GfBZUgnKlnZ7oVKqlm02/xBORLogAWHqXaotDpxP8wGhdcI+uwnoi8JymRi/7pI2VAn3Au7LoIRWxuXwts0upGX8OPzV+cbhPuQ==";
  };
  "services4-ed25519" = {
    hostNames = [HOSTS.services4];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAnw69/Lvz7d90q2qvE/wurhN9orjfYjA0HKzOuUu+UC";
  };
  "aibox-rsa" = {
    hostNames = [HOSTS.aibox];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQCam5Ma/6m7t/ZBwOLOnFUdbMguNYbt6KZnDHTC7q5hsb5wbyH1rXznOd6LiN+8xUM/9zK/+TVpD1gW0w2YoekmlH+3qQ8hM4dG3GInsr57kMeWK6yhGLtv6Y/b5O2yXoQI14BwD6CCVt6cciPPdzRyL9AonowkDOY0IllRFe62+lY7VXdlM7+tqWzlSrpFg6Byb8MsTXSCgeXfl249aCFjkYXyr3rD9CEvy6l+q0rmo19CYUMYxXasZ+4gttBFcQzaV/kzB3uzGDapPHmkvpcm9UzDirSJWeWq4Y+1YdrcsmKJ6M7u81MktpzD4XhiWzXmi/LD5gGRTDqC7+HaIG6krJDT1lrCOFhbB5N/dSYwrWx0z8CoOmNa23nqHZQBL8OgMeY/lPjrr7rKf2UtZ9jyj/YxwL4tIndHyGkJGAfUp/MfVyTExWwtLysujla5uKcMRtcQLPegVv98dAmAn87td2ifAodkZels9AJ1ZGIRySC0vItUkmyzJ+lFrNlm8F2uXu/+9JWn/hrvTs/DSWs1BvlNHQNgXB5HRa4PM4PQPMu7fVxaLUSWBbzSqSSV1kgLkt5cuNK0rlOor1oMTyQoN/pM/DYCG0QRIR8j1of770DWs9AgOrJFnF5imAhw1fjSaB9YXeVumNXGEpnSbEseaq7SkbCcoIGjp3AXEX9Bdw==";
  };
  "aibox-ed25519" = {
    hostNames = [HOSTS.aibox];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINqBPb161BuBRJTd5QvrIAdOEEvbPHmTpVmtUv592DHA";
  };
  # GitHub's own keys, not scanned-only: each was read off `api.github.com/meta`'s
  # `ssh_keys` on 2026-11-23 and cross-checked, byte for byte, against `ssh-keyscan
  # github.com` run from services1 over the network — the mirror of the rule the
  # services3 entry above applies to a scanned machine key, which is that a host key
  # copied out of a scan alone is exactly what this table exists to avoid.  Three types,
  # not two: GitHub presents whichever of its three it negotiates, and an ssh that has
  # one of them pinned is refused the moment it presents another.
  "github-com-ed25519" = {
    hostNames = ["github.com"];
    publicKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
  };
  "github-com-ecdsa-p256" = {
    hostNames = ["github.com"];
    publicKey = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBEmKSENjQEezOmxkZMy7opKgwFB9nkt5YRrYMjNuG5N87uRgg6CLrbo5wAdT/y6v0mKV0U2w0WZ2YB/++Tpockg=";
  };
  "github-com-rsa" = {
    hostNames = ["github.com"];
    publicKey = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQCj7ndNxQowgcQnjshcLrqPEiiphnt+VTTvDP6mHBL9j1aNUkY4Ue1gvwnGLVlOhGeYrnZaMgRK6+PKCUXaDbC7qtbW8gIkhL7aGCsOr/C56SJMy/BCZfxd1nWzAOxSDPgVsmerOBYfNqltV9/hWCqBywINIR+5dIg6JTJ72pcEpEjcYgXkE2YEFXV1JHnsKgbLWNlhScqb2UmyRkQyytRLtL+38TGxkxCflmO+5Z8CSSNY7GidjMIZ7Q4zMjA2n1nGrlTDkzwDCsw+wqFPGQA179cnfGWOWRVruj16z6XyvxvjJwbz0wQZ75XK5tKSb7FNyeIEs4TT4jk+S4dhPeAUC5y+bDYirYgM4GC7uEnztnZyaVWQ7B381AK4Qdrwt51ZqExKbQpTUNn+EjqoTwvqNj4kqx5QUCI0ThS/YkOxJCXmPUWZbhjpCg56i+2aB6CmK2JGhn57K5mj0MNdBXA4/WnwH6XoPWJzK5Nyu2zB3nAZp+S5hpQs+p1vN1/wsjk=";
  };
}
