"""Weight per leaf function of an `xctrace export` time-profile table.

An independent reading of the export, with the XML parser of the Python
standard library, to compare the decoder with:

    gunzip -c workload.time-profile.xml.gz | python3 own.py > workload.own.txt
"""

import collections
import sys
import xml.etree.ElementTree as ET

ids = {}


def resolve(element):
    """Register every id below an element, and follow a ref."""
    for child in element:
        resolve(child)
    if "ref" in element.attrib:
        return ids[element.attrib["ref"]]
    if "id" in element.attrib:
        ids[element.attrib["id"]] = element
    return element


own = collections.Counter()
for row in ET.parse(sys.stdin).getroot().iter("row"):
    weight, leaf = 0, "[no stack]"
    for child in row:
        value = resolve(child)
        if child.tag == "weight":
            weight = int(value.text)
        if child.tag == "tagged-backtrace" and len(value):
            leaf = resolve(value[0]).attrib["name"]
    own[leaf] += weight

for name, weight in sorted(own.items(), key=lambda item: (-item[1], item[0])):
    print(weight, name, sep="\t")
