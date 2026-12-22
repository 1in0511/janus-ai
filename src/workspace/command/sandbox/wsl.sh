set -eu
PATH=/usr/bin:/bin
export PATH
case "$(cat /proc/sys/kernel/osrelease)" in
  *[Ww][Ss][Ll]2*) ;;
  *) echo 'Janus requires a WSL2 distribution.' >&2; exit 126 ;;
esac
if [ ! -x /usr/bin/bwrap ]; then
  echo 'Install Bubblewrap (/usr/bin/bwrap) in the WSL2 distribution: run "sudo apt install bubblewrap" in its terminal (Ubuntu or Debian).' >&2
  exit 126
fi
# Bubblewrap before 0.8 refuses to start when given an option it does not know.
if /usr/bin/bwrap --help 2>/dev/null | grep -q -e "$disable_userns"; then
  set -- "$@" "$disable_userns"
fi

base=$PWD
workspace=$(wslpath -a "$workspace_windows")
for path in /usr /bin /sbin /lib /lib64 /etc/alternatives /etc/ld.so.cache /etc/resolv.conf /etc/hosts /etc/nsswitch.conf /etc/ssl/certs /etc/pki /etc/ca-certificates /var/lib/ca-certificates /etc/os-release /etc/localtime; do
  if [ -e "$path" ]; then
    set -- "$@" --ro-bind "$path" "$path"
  fi
done
# What the command installs comes first, then rustup's tools from the distribution's
# home, read-only, then the system's.
path=/janus-tmp/home/.cargo/bin:/janus-tmp/home/.local/bin
if [ -d "${HOME:-}/.rustup" ] && [ -d "$HOME/.cargo/bin" ]; then
  set -- "$@" --ro-bind "$HOME/.rustup" "$HOME/.rustup" \
    --ro-bind "$HOME/.cargo/bin" "$HOME/.cargo/bin" --setenv RUSTUP_HOME "$HOME/.rustup"
  path=$path:$HOME/.cargo/bin
fi
# Models write bash.
shell=/bin/sh
for bash in /usr/bin/bash /bin/bash; do
  if [ -x "$bash" ]; then
    shell=$bash
  fi
done
# The user by name, as whoami, Python's getpass and ssh look them up, without every
# account on the machine.
user=$(id -un 2>/dev/null || echo user)
printf '%s:x:%s:%s::/janus-tmp/home:%s\n' "$user" "$(id -u)" "$(id -g)" "$shell" > "$base/passwd"
printf '%s:x:%s:\n' "$user" "$(id -g)" > "$base/group"
set -- "$@" --bind "$workspace" /workspace --bind "$base/guest" /janus-tmp \
  --ro-bind "$base/command.sh" /janus-command --chdir "$workdir" \
  --ro-bind "$base/passwd" /etc/passwd --ro-bind "$base/group" /etc/group \
  --setenv USER "$user" --setenv LOGNAME "$user" \
  --setenv HOME /janus-tmp/home --setenv TMPDIR /janus-tmp/tmp \
  --setenv XDG_CACHE_HOME /janus-tmp/cache --setenv CARGO_HOME /janus-tmp/home/.cargo \
  --setenv PATH "$path:/usr/local/bin:/usr/bin:/bin" --setenv LANG C.UTF-8 \
  --setenv TERM dumb --setenv PYTHONUNBUFFERED 1 --setenv GIT_TERMINAL_PROMPT 0
# The workspace's own home and cache, kept from one command to the next.
if [ -n "$home_windows" ]; then
  set -- "$@" --bind "$(wslpath -a "$home_windows")" /janus-tmp/home \
    --bind "$(wslpath -a "$cache_windows")" /janus-tmp/cache
fi
# Commits carry the name and email of the distribution's git config, not a made-up one.
home=$base/guest/home
if [ -n "$home_windows" ]; then
  home=$(wslpath -a "$home_windows")
fi
if [ -x /usr/bin/git ] && ! /usr/bin/git config --file "$home/.gitconfig" user.name >/dev/null 2>&1; then
  for key in user.name user.email; do
    value=$(/usr/bin/git config --global "$key" 2>/dev/null || :)
    if [ -n "$value" ]; then
      /usr/bin/git config --file "$home/.gitconfig" "$key" "$value" 2>/dev/null || :
    fi
  done
fi
# Git metadata stays read-only; `.git` itself becomes a mount point, which cannot be
# renamed away and replaced. Each line of $guards is a mount and a workspace path.
while IFS= read -r guard; do
  [ -n "$guard" ] || continue
  set -- "$@" "${guard%% *}" "$workspace/${guard#* }" "/workspace/${guard#* }"
done <<EOF
$guards
EOF

# A dedicated PID namespace reaps the command's descendants when bwrap exits.
# The file lease also works if Windows terminates the wsl.exe relay abruptly.
exec 3<&0
/usr/bin/bwrap "$@" -- "$shell" /janus-command <&3 &
child=$!
(
  last=
  stale=0
  while kill -0 "$child" 2>/dev/null; do
    if [ ! -f "$base/lease" ]; then
      kill -KILL "$child" 2>/dev/null || :
      exit
    fi
    lease=$(cat "$base/lease" 2>/dev/null || :)
    if [ "$lease" = "$last" ] || [ -z "$lease" ]; then
      stale=$((stale + 1))
      if [ "$stale" -ge 12 ]; then
        kill -KILL "$child" 2>/dev/null || :
        exit
      fi
    else
      last=$lease
      stale=0
    fi
    sleep 1
  done
) </dev/null &
watch=$!
trap 'kill -KILL "$child" "$watch" 2>/dev/null || :' EXIT
trap 'exit 130' HUP INT TERM
status=0
wait "$child" || status=$?
exit "$status"
