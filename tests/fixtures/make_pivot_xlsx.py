"""Write pivot.xlsx: a workbook shaped like Excel's output with a pivot
table on 'Summary' over the sales on 'Data' (its cache, records and the
cells it shows), for PotatoSheet to carry through a save unchanged.

Only the Python standard library is used. Run:
    python3 tests/fixtures/make_pivot_xlsx.py
"""
import os
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
SML = "application/vnd.openxmlformats-officedocument.spreadsheetml"

SALES = [("East", 10), ("West", 20), ("East", 5), ("North", 7)]


def text(ref, s):
    return f'<c r="{ref}" t="inlineStr"><is><t>{s}</t></is></c>'


def num(ref, n):
    return f'<c r="{ref}"><v>{n}</v></c>'


def sheet(rows):
    body = "".join(f'<row r="{i + 1}">{"".join(cells)}</row>' for i, cells in enumerate(rows) if cells)
    return DECL + f'<worksheet xmlns="{MAIN}" xmlns:r="{R}"><sheetData>{body}</sheetData></worksheet>'


PARTS = {}

PARTS["[Content_Types].xml"] = DECL + f"""<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="{SML}.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SML}.worksheet+xml"/>
<Override PartName="/xl/worksheets/sheet2.xml" ContentType="{SML}.worksheet+xml"/>
<Override PartName="/xl/styles.xml" ContentType="{SML}.styles+xml"/>
<Override PartName="/xl/pivotTables/pivotTable1.xml" ContentType="{SML}.pivotTable+xml"/>
<Override PartName="/xl/pivotCache/pivotCacheDefinition1.xml" ContentType="{SML}.pivotCacheDefinition+xml"/>
<Override PartName="/xl/pivotCache/pivotCacheRecords1.xml" ContentType="{SML}.pivotCacheRecords+xml"/>
</Types>"""

PARTS["_rels/.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"""

PARTS["xl/workbook.xml"] = DECL + f"""<workbook xmlns="{MAIN}" xmlns:r="{R}"><sheets>
<sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Summary" sheetId="2" r:id="rId2"/>
</sheets><calcPr calcId="191029"/><pivotCaches><pivotCache cacheId="7" r:id="rId4"/></pivotCaches></workbook>"""

PARTS["xl/_rels/workbook.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="{R}/worksheet" Target="worksheets/sheet2.xml"/>
<Relationship Id="rId3" Type="{R}/styles" Target="styles.xml"/>
<Relationship Id="rId4" Type="{R}/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/>
</Relationships>"""

PARTS["xl/styles.xml"] = DECL + f"""<styleSheet xmlns="{MAIN}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
<cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"""

data = [[text("A1", "Region"), text("B1", "Sales")]]
for i, (region, sales) in enumerate(SALES, start=2):
    data.append([text(f"A{i}", region), num(f"B{i}", sales)])
data.append([text("D1", "Total"), f'<c r="E1"><f>SUM(B2:B5)</f><v>42</v></c>'])
data[0] += data.pop()
PARTS["xl/worksheets/sheet1.xml"] = sheet(data)

# What the pivot table shows, as Excel saves it: ordinary cells.
summary = [[text("A1", "Sales by region")], [], [text("A3", "Row Labels"), text("B3", "Sum of Sales")]]
for i, (region, total) in enumerate([("East", 15), ("North", 7), ("West", 20), ("Grand Total", 42)], start=4):
    summary.append([text(f"A{i}", region), num(f"B{i}", total)])
PARTS["xl/worksheets/sheet2.xml"] = sheet(summary)

PARTS["xl/worksheets/_rels/sheet2.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/pivotTable" Target="../pivotTables/pivotTable1.xml"/>
</Relationships>"""

PARTS["xl/pivotTables/pivotTable1.xml"] = DECL + f"""<pivotTableDefinition xmlns="{MAIN}" name="PivotTable1" cacheId="7" applyNumberFormats="0" applyBorderFormats="0" applyFontFormats="0" applyPatternFormats="0" applyAlignmentFormats="0" applyWidthHeightFormats="1" dataCaption="Values" updatedVersion="6" minRefreshableVersion="3" useAutoFormatting="1" itemPrintTitles="1" createdVersion="6" indent="0" outline="1" outlineData="1" multipleFieldFilters="0"><location ref="A3:B7" firstHeaderRow="1" firstDataRow="1" firstDataCol="1"/><pivotFields count="2"><pivotField axis="axisRow" showAll="0"><items count="4"><item x="0"/><item x="2"/><item x="1"/><item t="default"/></items></pivotField><pivotField dataField="1" showAll="0"/></pivotFields><rowFields count="1"><field x="0"/></rowFields><rowItems count="4"><i><x/></i><i><x v="1"/></i><i><x v="2"/></i><i t="grand"><x/></i></rowItems><colItems count="1"><i/></colItems><dataFields count="1"><dataField name="Sum of Sales" fld="1" baseField="0" baseItem="0"/></dataFields><pivotTableStyleInfo name="PivotStyleLight16" showRowHeaders="1" showColHeaders="1" showRowStripes="0" showColStripes="0" showLastColumn="1"/></pivotTableDefinition>"""

PARTS["xl/pivotTables/_rels/pivotTable1.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/pivotCacheDefinition" Target="../pivotCache/pivotCacheDefinition1.xml"/>
</Relationships>"""

PARTS["xl/pivotCache/pivotCacheDefinition1.xml"] = DECL + f"""<pivotCacheDefinition xmlns="{MAIN}" xmlns:r="{R}" r:id="rId1" refreshedBy="Finance team" createdVersion="6" refreshedVersion="6" minRefreshableVersion="3" recordCount="4"><cacheSource type="worksheet"><worksheetSource ref="A1:B5" sheet="Data"/></cacheSource><cacheFields count="2"><cacheField name="Region" numFmtId="0"><sharedItems count="3"><s v="East"/><s v="West"/><s v="North"/></sharedItems></cacheField><cacheField name="Sales" numFmtId="0"><sharedItems containsSemiMixedTypes="0" containsString="0" containsNumber="1" containsInteger="1" minValue="5" maxValue="20"/></cacheField></cacheFields></pivotCacheDefinition>"""

PARTS["xl/pivotCache/_rels/pivotCacheDefinition1.xml.rels"] = DECL + f"""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{R}/pivotCacheRecords" Target="pivotCacheRecords1.xml"/>
</Relationships>"""

index = {"East": 0, "West": 1, "North": 2}
records = "".join(f'<r><x v="{index[region]}"/><n v="{sales}"/></r>' for region, sales in SALES)
PARTS["xl/pivotCache/pivotCacheRecords1.xml"] = DECL + f'<pivotCacheRecords xmlns="{MAIN}" count="4">{records}</pivotCacheRecords>'

with zipfile.ZipFile(os.path.join(HERE, "pivot.xlsx"), "w", zipfile.ZIP_DEFLATED) as z:
    for name, content in PARTS.items():
        z.writestr(name, content.encode("utf-8"))
print("wrote pivot.xlsx")
