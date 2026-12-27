use rust_xlsxwriter::{Color, Format, Workbook, Worksheet, XlsxError};

use super::tables::{Cell, Document, Table};

const INK: Color = Color::RGB(0x12151F);
const COBALT: Color = Color::RGB(0x0846A9);
const MUTED: Color = Color::RGB(0x6B7280);

/// Portada con el resumen y una hoja por cada tabla.
pub fn render(document: &Document) -> Result<Vec<u8>, XlsxError> {
    let mut workbook = Workbook::new();
    let cover = workbook.add_worksheet();
    cover
        .set_name(document.indicators.title)?
        .set_screen_gridlines(false);
    let title = Format::new()
        .set_bold()
        .set_font_size(16)
        .set_font_color(INK);
    cover.write_with_format(0, 0, format!("WORKER · {}", document.title), &title)?;
    let mut row = 2;
    for (label, value) in &document.facts {
        cover.write_with_format(row, 0, *label, &Format::new().set_font_color(MUTED))?;
        cover.write(row, 1, value)?;
        row += 1;
    }
    write(cover, row + 1, &document.indicators)?;
    cover.set_column_width(0, 28)?.set_column_width(1, 26)?;

    for table in &document.tables {
        let sheet = workbook.add_worksheet();
        sheet.set_name(table.title)?;
        write(sheet, 0, table)?;
        sheet.set_freeze_panes(1, 0)?.autofit();
    }
    workbook.save_to_buffer()
}

fn write(sheet: &mut Worksheet, first: u32, table: &Table) -> Result<(), XlsxError> {
    let head = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(COBALT);
    for (column, header) in (0..).zip(&table.headers) {
        sheet.write_with_format(first, column, *header, &head)?;
    }
    for (row, cells) in (first + 1..).zip(&table.rows) {
        for (column, cell) in (0..).zip(cells) {
            match cell {
                // Siempre como texto: un nombre que empieza con «=» no es una fórmula.
                Cell::Text(text) => sheet.write_string(row, column, text)?,
                Cell::Number(value) => sheet.write_number(row, column, *value)?,
            };
        }
    }
    Ok(())
}
