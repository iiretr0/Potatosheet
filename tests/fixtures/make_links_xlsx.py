"""Write links.xlsx: a workbook shaped like Excel's output whose formulas
read another workbook (Prices.xlsx, not included), with the values Excel
cached from it, for PotatoSheet to calculate from and keep.

Only the Python standard library is used. Run:
    python3 tests/fixtures/make_links_xlsx.py
"""
import os
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
SML = "application/vnd.openxmlformats-officedocument.spreadsheetml"

PARTS = {}

PARTS["[Content_Types].xml"] = DECL + f"""<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="{SML}.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SML}.worksheet+xml"/>
<Override PartName="/xl/externalLinks/externalLink1.xml" ContentType="{SML}.externalLink+xml"/>
</Types>"""

PARTS["_rels/.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"""

PARTS["xl/workbook.xml"] = DECL + f"""<workbook xmlns="{MAIN}" xmlns:r="{R}"><sheets><sheet name="Orders" sheetId="1" r:id="rId1"/></sheets>
<externalReferences><externalReference r:id="rId2"/></externalReferences>
<definedNames><definedName name="Discount">[1]Prices!$B$4</definedName></definedNames><calcPr calcId="191029"/></workbook>"""

PARTS["xl/_rels/workbook.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="{R}/externalLink" Target="externalLinks/externalLink1.xml"/>
</Relationships>"""

PARTS["xl/worksheets/sheet1.xml"] = DECL + f"""<worksheet xmlns="{MAIN}"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>Apples</t></is></c><c r="B1"><v>3</v></c><c r="C1"><f>B1*[1]Prices!B2</f><v>15</v></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>Pears</t></is></c><c r="B2"><v>2</v></c><c r="C2"><f>B2*[1]Prices!B3</f><v>14</v></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>Total</t></is></c><c r="C3"><f>SUM(C1:C2)*(1-Discount)</f><v>26.1</v></c></row>
<row r="4"><c r="A4" t="str"><f>[1]Prices!A1</f><v>Fruit</v></c><c r="B4"><f>SUM([1]Prices!B2:B3)</f><v>12</v></c><c r="D4"><f>SUM(Orders:Orders!B1:B2)</f><v>5</v></c></row>
</sheetData></worksheet>"""

PARTS["xl/externalLinks/externalLink1.xml"] = DECL + f"""<externalLink xmlns="{MAIN}" xmlns:r="{R}"><externalBook r:id="rId1"><sheetNames><sheetName val="Prices"/></sheetNames><sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1" t="str"><v>Fruit</v></cell></row><row r="2"><cell r="B2"><v>5</v></cell></row><row r="3"><cell r="B3"><v>7</v></cell></row><row r="4"><cell r="B4"><v>0.1</v></cell></row></sheetData></sheetDataSet></externalBook></externalLink>"""

PARTS["xl/externalLinks/_rels/externalLink1.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/externalLinkPath" Target="Prices.xlsx" TargetMode="External"/>
</Relationships>"""

with zipfile.ZipFile(os.path.join(HERE, "links.xlsx"), "w", zipfile.ZIP_DEFLATED) as z:
    for name, content in PARTS.items():
        z.writestr(name, content.encode("utf-8"))
print("wrote links.xlsx")
