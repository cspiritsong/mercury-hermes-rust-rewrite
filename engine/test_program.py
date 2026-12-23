"""Print the path of one built test program from `cargo --message-format=json`. Args: test name."""
import json
import sys

for line in sys.stdin:
    try:
        item = json.loads(line)
    except ValueError:
        continue
    if item.get("executable") and item["target"]["name"] == sys.argv[1]:
        print(item["executable"])
