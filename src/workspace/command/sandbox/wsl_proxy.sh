# In WSL2's default NAT networking, 127.0.0.1 is the Linux machine, not Windows, where
# a proxy such as Clash listens: a proxy on localhost is reached at the Windows host's
# address, the default gateway, instead. Mirrored networking shares Windows' localhost.
proxy_for_wsl() {
  case "$1" in
    *[/@]localhost | *[/@]localhost[:/]* | *[/@]127.0.0.1 | *[/@]127.0.0.1[:/]*) ;;
    *) printf '%s' "$1"; return ;;
  esac
  if [ "$(wslinfo --networking-mode 2>/dev/null)" = mirrored ]; then
    printf '%s' "$1"
    return
  fi
  # The gateway is written in hex, its bytes in reverse: 0110A8C0 is 192.168.16.1.
  gateway=$(awk '$2 == "00000000" { print $3; exit }' "${janus_routes:-/proc/net/route}" 2>/dev/null)
  case "$gateway" in
    [0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f]) ;;
    *) printf '%s' "$1"; return ;;
  esac
  rest=${gateway#??}
  first=${gateway%??????}
  second=${rest%????}
  rest=${rest#??}
  third=${rest%??}
  fourth=${rest#??}
  host=$(printf '%d.%d.%d.%d' "0x$fourth" "0x$third" "0x$second" "0x$first")
  printf '%s' "$1" | sed -e "s#\([/@]\)localhost#\1$host#" -e "s#\([/@]\)127\.0\.0\.1#\1$host#"
}
