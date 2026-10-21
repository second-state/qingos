# 开发机上起服务端、建一个家庭：给 play.sh、tour.sh、real-day.sh、demo.sh source 用。
# 先设 PORT、DATA（SERVER_LOG 可选）。之后有：SRV、KID（子女的口令）、PAIR（设备的配对码）、WEB（进程号），
# 和 post /api/... '{json}'、kidget /api/...。数据目录里留着 dev-token：同一个目录再起，还是那个家。
cargo build --quiet --release -p family-server || exit 1
pkill -f "family-server --port $PORT" 2>/dev/null || true
env ${FAMILY_VOICE:+FAMILY_VOICE=$FAMILY_VOICE} target/release/family-server --port "$PORT" --host 127.0.0.1 --data "$DATA" > "${SERVER_LOG:-/dev/null}" 2>&1 & WEB=$!
SRV=http://127.0.0.1:$PORT
for _ in $(seq 50); do curl -s -o /dev/null "$SRV/" && break; sleep 0.1; done
if [ -s "$DATA/dev-token" ]; then
  KID=$(cat "$DATA/dev-token")
else
  KID=$(curl -s -X POST "$SRV/api/family" -H 'content-type: application/json' -d '{"family_name":"我们家","me":"小明"}' | python3 -c 'import json,sys;print(json.load(sys.stdin)["token"])')
  printf '%s' "$KID" > "$DATA/dev-token"
fi
post() { curl -s -X POST "$SRV$1" -H "Authorization: Bearer $KID" -H 'content-type: application/json' -d "$2" > /dev/null; }
kidget() { curl -s -H "Authorization: Bearer $KID" "$SRV$1"; }
PAIR=$(kidget /api/state | python3 -c 'import json,sys;print(json.load(sys.stdin)["family"]["pair_code"])')
