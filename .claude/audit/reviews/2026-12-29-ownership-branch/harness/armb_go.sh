# go.sh <exe>: one line per program and level, a foreign or double free is flagged
cd "$(dirname "$0")"
one(){ n=$2_$3; if "$1" build $2.axle -O $3 --alloc-stats -o $n.exe > $n.log 2>&1; then ./$n.exe > $n.out 2>&1; c=$?; echo "$n rc=$c $(tr -d '\r' < $n.out | grep -v alloc-stats | tr '\n' ' ' | cut -c1-120) $(grep -oE 'allocs=[0-9]+|frees=[0-9]+|foreign_frees=[0-9]+|DOUBLE FREE' $n.out | sort -u | tr '\n' ' ')"; else echo "$n BUILD $(sed 's/\x1b\[[0-9;]*m//g' $n.log | grep -m1 'Error' | cut -c1-110)"; fi; }
export -f one; ls *.axle | sed 's/.axle//' | while read f; do echo $f 0; echo $f 2; done | xargs -P 6 -L1 bash -c "one $1 \$0 \$1" | sort
