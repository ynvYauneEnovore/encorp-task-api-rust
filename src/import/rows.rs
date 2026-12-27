//! Lectura de las filas de un `.xlsx` o `.csv`, con sus errores por fila.

use std::{
    collections::HashMap,
    io::{self, Cursor, Read},
};

use calamine::{Data, Reader, Xlsx};
use chrono::NaiveDate;
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    error::{ApiResult, AppError},
    id::Id,
    tasks::{Priority, TaskStatus},
};

pub const MAX_ROWS: usize = 500;
const MAX_COLUMNS: u32 = 50;
/// Un archivo comprimido de 5 MB puede ocupar gigabytes al abrirse.
const MAX_UNPACKED: u64 = 50 * 1024 * 1024;

#[derive(Debug, Serialize, ToSchema)]
pub struct ImportRow {
    /// Número de fila en el archivo.
    pub line: usize,
    pub title: String,
    pub description: Option<String>,
    pub priority: Priority,
    pub status: TaskStatus,
    pub due_date: Option<NaiveDate>,
    /// Correo o nombre, como está en el archivo.
    pub assignee: Option<String>,
    pub assigned_membership_id: Option<Id>,
    pub milestone: Option<String>,
    pub milestone_id: Option<Id>,
    pub labels: Vec<String>,
    /// Con errores, la fila no se importa.
    pub errors: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Column {
    Title,
    Description,
    Priority,
    Status,
    DueDate,
    Assignee,
    Labels,
    Milestone,
}

/// Minúsculas, sin tildes y con un solo espacio entre palabras.
pub fn fold(text: &str) -> String {
    let plain: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn column(header: &str) -> Option<Column> {
    Some(match fold(header).as_str() {
        "titulo" | "title" | "tarea" => Column::Title,
        "descripcion" | "description" => Column::Description,
        "prioridad" | "priority" => Column::Priority,
        "estado" | "status" => Column::Status,
        "fecha limite" | "fecha de entrega" | "vencimiento" | "due date" | "due" => Column::DueDate,
        "asignado" | "asignado a" | "asignado email" | "responsable" | "assignee" | "email" => {
            Column::Assignee
        }
        "etiquetas" | "labels" => Column::Labels,
        "hito" | "sprint" | "milestone" => Column::Milestone,
        _ => return None,
    })
}

fn priority(text: &str) -> Option<Priority> {
    Some(match fold(text).as_str() {
        "critica" | "critical" | "urgente" => Priority::Critical,
        "alta" | "high" => Priority::High,
        "" | "media" | "medium" | "normal" => Priority::Medium,
        "baja" | "low" => Priority::Low,
        _ => return None,
    })
}

fn status(text: &str) -> Option<TaskStatus> {
    Some(match fold(text).as_str() {
        "backlog" | "pendiente" => TaskStatus::Backlog,
        "" | "por hacer" | "todo" | "to do" => TaskStatus::Todo,
        "en progreso" | "in progress" | "en curso" => TaskStatus::InProgress,
        "en pruebas" | "testing" | "revision" | "review" => TaskStatus::Testing,
        "completado" | "completada" | "hecho" | "done" | "terminado" => TaskStatus::Done,
        _ => return None,
    })
}

/// `2026-12-31`, con o sin hora, o `31/12/2026`.
fn date(text: &str) -> Option<NaiveDate> {
    let iso = text.get(..10).unwrap_or(text);
    NaiveDate::parse_from_str(iso, "%Y-%m-%d").ok().or_else(|| {
        let text = text.replace(['.', '-'], "/");
        let four_digits = text.rsplit('/').next().is_some_and(|year| year.len() == 4);
        four_digits
            .then(|| NaiveDate::parse_from_str(&text, "%d/%m/%Y").ok())
            .flatten()
    })
}

fn row(line: usize, values: &HashMap<Column, String>) -> ImportRow {
    let get = |column| values.get(&column).map_or("", |value| value.trim());
    let optional = |column| Some(get(column).to_owned()).filter(|value| !value.is_empty());
    let mut errors = Vec::new();
    let mut check = |valid: bool, message: String| {
        if !valid {
            errors.push(message);
        }
    };
    let title = get(Column::Title);
    let (level, state) = (priority(get(Column::Priority)), status(get(Column::Status)));
    let due = optional(Column::DueDate).map(|text| (date(&text), text));
    check(!title.is_empty(), "Falta el título".into());
    check(
        title.chars().count() <= 200,
        "El título supera los 200 caracteres".into(),
    );
    check(
        level.is_some(),
        format!("Prioridad desconocida: {}", get(Column::Priority)),
    );
    check(
        state.is_some(),
        format!("Estado desconocido: {}", get(Column::Status)),
    );
    if let Some((None, text)) = &due {
        check(false, format!("Fecha inválida: {text}"));
    }
    let mut labels: Vec<String> = Vec::new();
    for label in get(Column::Labels).split([',', ';', '|']) {
        let label = label.trim().to_lowercase();
        if !label.is_empty() && !labels.contains(&label) {
            labels.push(label);
        }
    }
    check(
        labels.len() <= 10 && labels.iter().all(|label| label.chars().count() <= 30),
        "Hasta 10 etiquetas de 30 caracteres".into(),
    );
    ImportRow {
        line,
        title: title.to_owned(),
        description: optional(Column::Description),
        priority: level.unwrap_or(Priority::Medium),
        status: state.unwrap_or(TaskStatus::Todo),
        due_date: due.and_then(|(date, _)| date),
        assignee: optional(Column::Assignee),
        assigned_membership_id: None,
        milestone: optional(Column::Milestone),
        milestone_id: None,
        labels,
        errors,
    }
}

pub fn parse(name: &str, bytes: &[u8]) -> ApiResult<Vec<ImportRow>> {
    let name = name.to_lowercase();
    let table = if name.ends_with(".xlsx") {
        from_xlsx(bytes)?
    } else if name.ends_with(".csv") {
        from_csv(bytes)?
    } else {
        return Err(AppError::invalid("Usa un archivo .xlsx o .csv."));
    };
    let mut rows = table.into_iter();
    let headers: Vec<Option<Column>> = rows
        .next()
        .map(|(_, cells)| cells.iter().map(|header| column(header)).collect())
        .unwrap_or_default();
    if !headers.contains(&Some(Column::Title)) {
        return Err(AppError::invalid(
            "La primera fila debe tener una columna Título.",
        ));
    }
    let rows: Vec<ImportRow> = rows
        .filter(|(_, cells)| cells.iter().any(|cell| !cell.trim().is_empty()))
        .map(|(line, cells)| {
            let mut values = HashMap::new();
            for (column, cell) in headers.iter().zip(cells) {
                if let Some(column) = column {
                    values.entry(*column).or_insert(cell);
                }
            }
            row(line, &values)
        })
        .collect();
    if rows.len() > MAX_ROWS {
        return Err(AppError::invalid(format!(
            "Máximo {MAX_ROWS} filas por importación."
        )));
    }
    Ok(rows)
}

type Lines = Vec<(usize, Vec<String>)>;

fn from_csv(bytes: &[u8]) -> ApiResult<Lines> {
    // Excel en español guarda los CSV en Windows-1252 y separados por punto y coma.
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_owned(),
        Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
    };
    let header = text.lines().next().unwrap_or_default();
    let count = |separator| header.matches(separator).count();
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(if count(';') > count(',') { b';' } else { b',' })
        .from_reader(text.as_bytes());
    let mut lines = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|_| AppError::invalid("No se pudo leer el CSV."))?;
        // La posición del registro apunta a las líneas vacías que lo preceden.
        let (line, byte) = record
            .position()
            .map_or((0, 0), |position| (position.line(), position.byte()));
        let [line, byte] = [line, byte].map(|n| usize::try_from(n).unwrap_or(0));
        let blank = text[byte..]
            .bytes()
            .take_while(|byte| b"\r\n".contains(byte))
            .filter(|&byte| byte == b'\n')
            .count();
        lines.push((line + blank, record.iter().map(str::to_owned).collect()));
    }
    Ok(lines)
}

fn from_xlsx(bytes: &[u8]) -> ApiResult<Lines> {
    let unreadable = || AppError::invalid("No se pudo leer el Excel.");
    check_unpacked_size(bytes)?;
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).map_err(|_| unreadable())?;
    let sheet = book.sheet_names().first().cloned().ok_or_else(unreadable)?;
    // Celda por celda: una sola en la última fila haría reservar la hoja completa.
    let mut reader = book
        .worksheet_cells_reader(&sheet)
        .map_err(|_| unreadable())?;
    let mut lines: Lines = Vec::new();
    while let Some(cell) = reader.next_cell().map_err(|_| unreadable())? {
        let (row, column) = cell.get_position();
        if column >= MAX_COLUMNS {
            continue;
        }
        let text = show(&Data::from(cell.get_value().clone()));
        if text.trim().is_empty() {
            continue;
        }
        let line = row as usize + 1;
        if lines.last().is_none_or(|(last, _)| *last != line) {
            // Con el encabezado y una más se sabe que hay demasiadas.
            if lines.len() > MAX_ROWS + 1 {
                break;
            }
            lines.push((line, Vec::new()));
        }
        if let Some((_, cells)) = lines.last_mut() {
            let column = column as usize;
            if cells.len() <= column {
                cells.resize(column + 1, String::new());
            }
            cells[column] = text;
        }
    }
    Ok(lines)
}

fn show(value: &Data) -> String {
    match value {
        Data::DateTime(date) if date.is_datetime() => {
            let (year, month, day, ..) = date.to_ymd_hms_milli();
            format!("{year:04}-{month:02}-{day:02}")
        }
        Data::Error(_) => String::new(),
        value => value.to_string(),
    }
}

/// Descomprime sin guardar: el tamaño que declara el archivo puede ser falso.
fn check_unpacked_size(bytes: &[u8]) -> ApiResult<()> {
    let unreadable = |_| AppError::invalid("No se pudo leer el Excel.");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(unreadable)?;
    let mut left = MAX_UNPACKED;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(unreadable)?;
        let read = io::copy(&mut entry.take(left + 1), &mut io::sink())
            .map_err(|_| AppError::invalid("No se pudo leer el Excel."))?;
        left = left
            .checked_sub(read)
            .ok_or_else(|| AppError::invalid("El Excel contiene demasiados datos."))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_csv_from_spanish_excel() {
        let csv = "T\u{ed}tulo;Prioridad;Estado;Fecha l\u{ed}mite;Etiquetas\nUna;Alta;Hecho;31/12/2026;A, b\n\n;x;y;31/02/2026;\n";
        let latin: Vec<u8> = csv.chars().map(|c| c as u8).collect();
        for bytes in [csv.as_bytes(), &latin] {
            let rows = parse("tareas.CSV", bytes).ok().unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!((rows[0].line, rows[0].title.as_str()), (2, "Una"));
            assert_eq!(
                (rows[0].priority, rows[0].status),
                (Priority::High, TaskStatus::Done)
            );
            assert_eq!(rows[0].due_date.unwrap().to_string(), "2026-12-31");
            assert_eq!(rows[0].labels, ["a", "b"]);
            assert!(rows[0].errors.is_empty());
            assert_eq!((rows[1].line, rows[1].errors.len()), (4, 4));
        }
    }

    #[test]
    fn rejects_files_without_a_title_column() {
        assert!(parse("a.csv", b"Estado\nHecho\n").is_err());
        assert!(parse("a.csv", b"").is_err());
        assert!(parse("a.xlsx", b"no es un excel").is_err());
        assert!(parse("a.pdf", b"").is_err());
    }

    #[test]
    fn a_cell_in_the_last_row_does_not_fill_the_memory() {
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write(0, 0, "Título").unwrap();
        sheet.write(1_048_575, 0, "Última").unwrap();
        sheet.write(1_048_575, 16_383, "x").unwrap();
        let rows = parse("a.xlsx", &book.save_to_buffer().unwrap())
            .ok()
            .unwrap();
        assert_eq!((rows.len(), rows[0].line), (1, 1_048_576));
    }

    #[test]
    fn understands_common_dates() {
        for text in [
            "2026-03-05",
            "2026-03-05T10:00:00",
            "5/3/2026",
            "05-03-2026",
            "05.03.2026",
        ] {
            assert_eq!(date(text).unwrap().to_string(), "2026-03-05", "{text}");
        }
        for text in ["5/3/26", "2026-02-30", "mañana"] {
            assert!(date(text).is_none(), "{text}");
        }
    }
}
