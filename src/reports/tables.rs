//! El reporte como títulos y tablas, listo para cualquier formato.

use chrono::{TimeDelta, Utc};

use super::{Progress, Report};
use crate::{
    preferences::Locale,
    tasks::{Priority, TaskStatus},
};

pub enum Cell {
    Text(String),
    Number(f64),
}

pub struct Table {
    pub title: &'static str,
    pub headers: Vec<&'static str>,
    pub rows: Vec<Vec<Cell>>,
}

pub struct Document {
    pub title: &'static str,
    pub facts: Vec<(&'static str, String)>,
    pub indicators: Table,
    pub tables: Vec<Table>,
    pub empty: &'static str,
    pub page: &'static str,
}

fn number(value: i64) -> Cell {
    Cell::Number(value as f64)
}

fn hours(minutes: i64) -> Cell {
    Cell::Number((minutes as f64 / 60.0 * 100.0).round() / 100.0)
}

fn percent(progress: &Progress) -> Cell {
    let total = progress.total().max(1) as f64;
    Cell::Number((progress.done as f64 / total * 100.0).round())
}

pub fn document(report: &Report, locale: Locale) -> Document {
    let t = |es: &'static str, en: &'static str| match locale {
        Locale::Es => es,
        Locale::En => en,
    };
    let status = |status: TaskStatus| match status {
        TaskStatus::Backlog => "Backlog",
        TaskStatus::Todo => t("Por hacer", "To do"),
        TaskStatus::InProgress => t("En progreso", "In progress"),
        TaskStatus::Testing => t("En pruebas", "Testing"),
        TaskStatus::Done => t("Completado", "Done"),
    };
    let priority = |priority: Priority| match priority {
        Priority::Critical => t("Crítica", "Critical"),
        Priority::High => t("Alta", "High"),
        Priority::Medium => t("Media", "Medium"),
        Priority::Low => t("Baja", "Low"),
    };
    let (open, done) = (t("Abiertas", "Open"), t("Completadas", "Done"));
    let (total, count) = (t("Total", "Total"), t("Cantidad", "Count"));
    let (progress, tracked) = (t("Avance (%)", "Progress (%)"), t("Horas", "Hours"));
    let local = Utc::now() - TimeDelta::hours(4);
    let scope = report
        .project_name
        .clone()
        .unwrap_or_else(|| t("Todos los proyectos", "All projects").into());
    let named = |label: &str, value: Cell| vec![Cell::Text(label.to_owned()), value];

    Document {
        title: t("Reporte de trabajo", "Work report"),
        facts: vec![
            (
                t("Generado", "Generated"),
                local
                    .format(t("%d/%m/%Y %H:%M", "%Y-%m-%d %H:%M"))
                    .to_string(),
            ),
            (t("Alcance", "Scope"), scope),
            (
                t("Periodo de horas", "Time window"),
                format!("{} {}", report.days, t("días", "days")),
            ),
        ],
        indicators: Table {
            title: t("Resumen", "Summary"),
            headers: vec![t("Indicador", "Metric"), t("Valor", "Value")],
            rows: vec![
                named(open, number(report.tasks.open)),
                named(done, number(report.tasks.done)),
                named(t("Vencidas", "Overdue"), number(report.overdue)),
                named(tracked, hours(report.tracked_minutes)),
                named(progress, percent(&report.tasks)),
            ],
        },
        tables: vec![
            Table {
                title: t("Por estado", "By status"),
                headers: vec![t("Estado", "Status"), count],
                rows: report
                    .by_status
                    .iter()
                    .map(|row| named(status(row.status), number(row.count)))
                    .collect(),
            },
            Table {
                title: t("Por prioridad", "By priority"),
                headers: vec![t("Prioridad", "Priority"), count],
                rows: report
                    .by_priority
                    .iter()
                    .map(|row| named(priority(row.priority), number(row.count)))
                    .collect(),
            },
            Table {
                title: t("Proyectos", "Projects"),
                headers: vec![
                    t("Proyecto", "Project"),
                    open,
                    done,
                    total,
                    progress,
                    tracked,
                ],
                rows: report
                    .projects
                    .iter()
                    .map(|project| {
                        vec![
                            Cell::Text(format!("{} · {}", project.key_code, project.name)),
                            number(project.tasks.open),
                            number(project.tasks.done),
                            number(project.tasks.total()),
                            percent(&project.tasks),
                            hours(project.tracked_minutes),
                        ]
                    })
                    .collect(),
            },
            Table {
                title: t("Personas", "People"),
                headers: vec![t("Persona", "Person"), open, done, total, tracked],
                rows: report
                    .people
                    .iter()
                    .map(|person| {
                        let name = person.name.clone();
                        vec![
                            Cell::Text(
                                name.unwrap_or_else(|| t("Sin asignar", "Unassigned").into()),
                            ),
                            number(person.tasks.open),
                            number(person.tasks.done),
                            number(person.tasks.total()),
                            hours(person.tracked_minutes),
                        ]
                    })
                    .collect(),
            },
        ],
        empty: t("Sin datos", "No data"),
        page: t("Página", "Page"),
    }
}
