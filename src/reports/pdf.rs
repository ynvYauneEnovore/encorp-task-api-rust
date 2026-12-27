//! Usa Helvetica, que todo lector de PDF trae: no hay que incrustar fuentes, pero
//! solo cubre alfabetos occidentales; el resto de caracteres sale como `?`.

use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr};

use super::tables::{Cell, Document, Table};

const WIDTH: f32 = 595.0;
const HEIGHT: f32 = 842.0;
const MARGIN: f32 = 48.0;
const INNER: f32 = WIDTH - 2.0 * MARGIN;
const BOTTOM: f32 = HEIGHT - 60.0;
const ROW: f32 = 20.0;

type Rgb = [f32; 3];
const INK: Rgb = [0.071, 0.082, 0.122];
const COBALT: Rgb = [0.031, 0.275, 0.663];
const MUTED: Rgb = [0.42, 0.447, 0.502];
const RULE: Rgb = [0.898, 0.906, 0.922];
const ZEBRA: Rgb = [0.969, 0.969, 0.961];
const WHITE: Rgb = [1.0, 1.0, 1.0];

/// Anchos de Helvetica del espacio a la tilde, en milésimas del tamaño.
#[rustfmt::skip]
const REGULAR: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
#[rustfmt::skip]
const BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

const ELLIPSIS: u8 = 0x85;

/// Texto en WinAnsi, la codificación de las fuentes incluidas en los lectores.
fn encode(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c {
            ' '..='~' | '\u{a0}'..='\u{ff}' => c as u32 as u8,
            '€' => 0x80,
            '…' => ELLIPSIS,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            _ => b'?',
        })
        .collect()
}

/// Letra sin tilde, que mide lo mismo que la acentuada.
fn base(byte: u8) -> u8 {
    match byte {
        0xC0..=0xC5 => b'A',
        0xC7 => b'C',
        0xC8..=0xCB => b'E',
        0xCC..=0xCF => b'I',
        0xD1 => b'N',
        0xD2..=0xD6 => b'O',
        0xD9..=0xDC => b'U',
        0xE7 => b'c',
        0xEC..=0xEF => b'i',
        0xF1 => b'n',
        0xF2..=0xF6 => b'o',
        0xF9..=0xFC => b'u',
        0xB7 => b'.',
        0xE0..=0xFF => b'a',
        other => other,
    }
}

#[derive(Clone, Copy)]
struct Font {
    bold: bool,
    size: f32,
}

impl Font {
    fn width(self, text: &[u8]) -> f32 {
        let widths = if self.bold { &BOLD } else { &REGULAR };
        let sum: u32 = text
            .iter()
            .map(|&byte| {
                let index = usize::from(base(byte)).wrapping_sub(32);
                u32::from(widths.get(index).copied().unwrap_or(1000))
            })
            .sum();
        sum as f32 * self.size / 1000.0
    }

    /// Recorta el texto que no cabe y lo termina en «…».
    fn fit(self, text: &str, max: f32) -> Vec<u8> {
        let mut text = encode(text);
        if self.width(&text) <= max {
            return text;
        }
        while !text.is_empty() && self.width(&text) + self.size > max {
            text.pop();
        }
        text.push(ELLIPSIS);
        text
    }
}

/// Páginas en construcción. Las alturas se miden desde arriba.
struct Pages {
    done: Vec<Content>,
    current: Content,
    y: f32,
}

impl Pages {
    fn text(&mut self, x: f32, y: f32, font: Font, color: Rgb, text: &[u8]) {
        let [r, g, b] = color;
        let name = if font.bold { Name(b"B") } else { Name(b"R") };
        self.current
            .set_fill_rgb(r, g, b)
            .begin_text()
            .set_font(name, font.size)
            .next_line(x, HEIGHT - y)
            .show(Str(text))
            .end_text();
    }

    fn fill(&mut self, x: f32, y: f32, width: f32, height: f32, [r, g, b]: Rgb) {
        self.current
            .set_fill_rgb(r, g, b)
            .rect(x, HEIGHT - y - height, width, height)
            .fill_nonzero();
    }

    fn next_page(&mut self) {
        self.done
            .push(std::mem::replace(&mut self.current, Content::new()));
        self.y = MARGIN;
    }

    fn row(&mut self, cells: &[(String, bool)], font: Font, color: Rgb) {
        // La primera columna es la de los nombres.
        let unit = INNER / (cells.len() as f32 + 1.4);
        let mut x = MARGIN;
        for (column, (text, right)) in cells.iter().enumerate() {
            let width = if column == 0 { unit * 2.4 } else { unit };
            let text = font.fit(text, width - 12.0);
            let start = if *right {
                x + width - 6.0 - font.width(&text)
            } else {
                x + 6.0
            };
            self.text(start, self.y + 13.0, font, color, &text);
            x += width;
        }
        self.y += ROW;
    }

    fn header(&mut self, table: &Table) {
        self.fill(MARGIN, self.y, INNER, ROW, INK);
        let cells: Vec<_> = table
            .headers
            .iter()
            .enumerate()
            .map(|(column, header)| ((*header).to_owned(), column > 0))
            .collect();
        self.row(
            &cells,
            Font {
                bold: true,
                size: 8.5,
            },
            WHITE,
        );
    }

    fn table(&mut self, table: &Table, empty: &str) {
        let regular = Font {
            bold: false,
            size: 8.5,
        };
        if self.y + 20.0 + 2.0 * ROW > BOTTOM {
            self.next_page();
        }
        self.text(
            MARGIN,
            self.y + 9.0,
            Font {
                bold: true,
                size: 11.0,
            },
            COBALT,
            &encode(table.title),
        );
        self.y += 18.0;
        self.header(table);
        if table.rows.is_empty() {
            self.row(&[(empty.to_owned(), false)], regular, MUTED);
        }
        for (index, cells) in table.rows.iter().enumerate() {
            if self.y + ROW > BOTTOM {
                self.next_page();
                self.header(table);
            }
            if index % 2 == 1 {
                self.fill(MARGIN, self.y, INNER, ROW, ZEBRA);
            }
            let cells: Vec<_> = cells.iter().map(show).collect();
            self.row(&cells, regular, INK);
        }
        self.y += 18.0;
    }

    fn cards(&mut self, indicators: &Table) {
        let cards = &indicators.rows;
        let width = (INNER - 10.0 * (cards.len() as f32 - 1.0)) / cards.len() as f32;
        let [r, g, b] = RULE;
        for (index, card) in cards.iter().enumerate() {
            let x = MARGIN + index as f32 * (width + 10.0);
            self.current
                .set_stroke_rgb(r, g, b)
                .rect(x, HEIGHT - self.y - 54.0, width, 54.0)
                .stroke();
            let [label, value] = [show(&card[0]).0, show(&card[1]).0];
            let small = Font {
                bold: false,
                size: 8.0,
            };
            let big = Font {
                bold: true,
                size: 18.0,
            };
            self.text(
                x + 10.0,
                self.y + 17.0,
                small,
                MUTED,
                &small.fit(&label, width - 20.0),
            );
            self.text(
                x + 10.0,
                self.y + 40.0,
                big,
                INK,
                &big.fit(&value, width - 20.0),
            );
        }
        self.y += 72.0;
    }
}

/// Texto de una celda y si va alineado a la derecha.
fn show(cell: &Cell) -> (String, bool) {
    match cell {
        Cell::Text(text) => (text.clone(), false),
        Cell::Number(value) => (value.to_string(), true),
    }
}

pub fn render(document: &Document) -> Vec<u8> {
    let regular = |size| Font { bold: false, size };
    let mut pages = Pages {
        done: Vec::new(),
        current: Content::new(),
        y: 88.0,
    };
    pages.fill(0.0, 0.0, WIDTH, 6.0, COBALT);
    pages.text(
        MARGIN,
        50.0,
        Font {
            bold: true,
            size: 20.0,
        },
        INK,
        b"WORKER",
    );
    pages.text(MARGIN, 68.0, regular(12.0), MUTED, &encode(document.title));
    for (label, value) in &document.facts {
        let label = encode(&format!("{label}: "));
        let font = regular(9.0);
        pages.text(MARGIN, pages.y, font, MUTED, &label);
        let start = MARGIN + font.width(&label);
        pages.text(
            start,
            pages.y,
            font,
            INK,
            &font.fit(value, WIDTH - MARGIN - start),
        );
        pages.y += 13.0;
    }
    pages.cards(&document.indicators);
    for table in &document.tables {
        pages.table(table, document.empty);
    }
    pages.next_page();
    write(document, pages.done)
}

fn write(document: &Document, contents: Vec<Content>) -> Vec<u8> {
    let [catalog, tree, info, regular, bold] = [1, 2, 3, 4, 5].map(Ref::new);
    let count = contents.len() as i32;
    let page_id = |index: i32| Ref::new(10 + index * 2);
    let mut pdf = Pdf::new();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree).kids((0..count).map(page_id)).count(count);
    let title = format!("WORKER · {}", document.title);
    pdf.document_info(info).title(TextStr(&title));
    for (id, name) in [(regular, &b"Helvetica"[..]), (bold, b"Helvetica-Bold")] {
        pdf.type1_font(id)
            .base_font(Name(name))
            .encoding_predefined(Name(b"WinAnsiEncoding"));
    }
    for (index, mut content) in (0..).zip(contents) {
        let small = Font {
            bold: false,
            size: 8.0,
        };
        let number = encode(&format!("{} {} / {count}", document.page, index + 1));
        let [r, g, b] = MUTED;
        content
            .set_fill_rgb(r, g, b)
            .begin_text()
            .set_font(Name(b"R"), small.size)
            .next_line(WIDTH - MARGIN - small.width(&number), 30.0)
            .show(Str(&number))
            .end_text();
        let id = page_id(index);
        let stream = Ref::new(id.get() + 1);
        let mut page = pdf.page(id);
        page.media_box(Rect::new(0.0, 0.0, WIDTH, HEIGHT));
        page.parent(tree).contents(stream);
        page.resources()
            .fonts()
            .pair(Name(b"R"), regular)
            .pair(Name(b"B"), bold);
        page.finish();
        pdf.stream(stream, &content.finish());
    }
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_shortens_text() {
        let font = Font {
            bold: false,
            size: 10.0,
        };
        assert_eq!(font.width(&encode("año")), font.width(b"ano"));
        assert_eq!(font.fit("corto", 100.0), b"corto");
        let short = font.fit("un nombre demasiado largo", 60.0);
        assert!(font.width(&short) <= 60.0 && short.ends_with(&[ELLIPSIS]));
        assert_eq!(encode("ñ 漢 —"), [0xF1, b' ', b'?', b' ', 0x97]);
    }

    #[test]
    fn long_tables_continue_on_the_next_page() {
        let table = |count| Table {
            title: "Proyectos",
            headers: vec![
                "Proyecto",
                "Abiertas",
                "Completadas",
                "Total",
                "Avance (%)",
                "Horas",
            ],
            rows: (0..count)
                .map(|n| {
                    let name = Cell::Text(format!(
                        "WEB · Añadir un nombre de proyecto bastante largo {n}"
                    ));
                    let numbers = [1.0, 20.0, 300.0, 45.0, 12.25].map(Cell::Number);
                    std::iter::once(name).chain(numbers).collect()
                })
                .collect(),
        };
        let mut indicators = table(5);
        indicators.title = "Resumen";
        let document = Document {
            title: "Reporte de trabajo",
            facts: vec![("Alcance", "Todos los proyectos".into())],
            indicators,
            tables: vec![table(60), table(0)],
            empty: "Sin datos",
            page: "Página",
        };
        let pdf = render(&document);
        assert!(pdf.windows(8).any(|bytes| bytes == b"/Count 3"));
    }
}
