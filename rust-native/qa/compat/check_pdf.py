import sys
from pathlib import Path

from pypdf import PdfReader
import pypdfium2 as pdfium

source = Path(sys.argv[1])
destination = Path(sys.argv[2])
reader = PdfReader(source)
assert len(reader.pages) == 1
text = reader.pages[0].extract_text()
assert "可复制的中文文本" in text and "繁體" in text and "English" in text
assert len(reader.pages[0]["/Annots"]) == 1
document = pdfium.PdfDocument(source)
document[0].render(scale=1.6).to_pil().save(destination)
print("PDF extractable CJK and English text, single-page rendering, and link annotation passed.")
