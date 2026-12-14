import json
import sys
from pathlib import Path

# Add parent of src to path for imports
sys.path.insert(0, str(Path(__file__).parent))

from token_budget import status

if __name__ == "__main__":
    try:
        result = status()
        print(json.dumps(result, indent=2, default=str))
    except Exception as e:
        print(json.dumps({"error": str(e)}, indent=2), file=sys.stderr)
        sys.exit(1)
