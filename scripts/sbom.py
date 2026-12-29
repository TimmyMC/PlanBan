"""Convert the target's locked Cargo tree to a flat CycloneDX component list."""
import json
import sys
import uuid

components = []
for name, version in sorted({tuple(line.split()[:2]) for line in sys.stdin}):
    components.append(dict(type='library', name=name, version=version.removeprefix('v')))
json.dump(dict(bomFormat='CycloneDX', specVersion='1.5', serialNumber=uuid.uuid4().urn,
               version=1, components=components), sys.stdout)
