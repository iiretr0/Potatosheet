//! Ready-made workbooks offered under File › New.

use potatosheet::app::AppState;

pub struct Template {
    pub name: &'static str,
    pub blurb: &'static str,
    /// Colour of the thumbnail's header band.
    pub color: [u8; 3],
    pub sheet: &'static str,
    /// A table over these cells, if any: (name, c0, r0, c1, r1).
    pub table: Option<(&'static str, u32, u32, u32, u32)>,
    rows: fn() -> Vec<Vec<String>>,
}

pub const BLANK_COLOR: [u8; 3] = [33, 115, 70];

fn grid(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect()
}

fn budget() -> Vec<Vec<String>> {
    grid(&[
        &["Monthly Budget"],
        &[],
        &["Income", "Amount"],
        &["Salary", "3200"],
        &["Freelance", "450"],
        &["Other", "0"],
        &["Total income", "=SUM(B4:B6)"],
        &[],
        &["Expenses", "Budget", "Actual", "Difference"],
        &["Rent", "1100", "1100", "=B10-C10"],
        &["Groceries", "400", "365", "=B11-C11"],
        &["Utilities", "150", "172", "=B12-C12"],
        &["Transport", "120", "95", "=B13-C13"],
        &["Phone & internet", "80", "80", "=B14-C14"],
        &["Entertainment", "150", "210", "=B15-C15"],
        &["Savings", "500", "500", "=B16-C16"],
        &["Total expenses", "=SUM(B10:B16)", "=SUM(C10:C16)", "=B17-C17"],
        &[],
        &["Left over", "=B7-C17"],
        &["Savings rate", "=ROUND(C16/B7*100,1)&\"%\""],
    ])
}

fn todo() -> Vec<Vec<String>> {
    grid(&[
        &["Task", "Owner", "Due", "Priority", "Status"],
        &["Plan the kickoff meeting", "Sam", "2027-01-12", "High", "Done"],
        &["Draft the budget", "Alex", "2027-01-15", "High", "In progress"],
        &["Book the venue", "Jordan", "2027-01-20", "Medium", "Not started"],
        &["Send the invitations", "Sam", "2027-01-22", "Medium", "Not started"],
        &["Order supplies", "Alex", "2027-01-25", "Low", "Not started"],
        &[],
        &["Done", "=COUNTIF(E2:E6,\"Done\")"],
        &["Still open", "=COUNTA(A2:A6)-B8"],
        &["Progress", "=ROUND(B8/COUNTA(A2:A6)*100,0)&\"%\""],
    ])
}

fn loan() -> Vec<Vec<String>> {
    let mut rows = grid(&[
        &["Loan Calculator"],
        &[],
        &["Loan amount", "250000"],
        &["Annual interest rate", "0.045"],
        &["Years", "30"],
        &["Monthly payment", "=ROUND(PMT(B4/12,B5*12,-B3),2)"],
        &["Total paid", "=B6*B5*12"],
        &["Total interest", "=B7-B3"],
        &[],
        &["Month", "Payment", "Interest", "Principal", "Balance"],
        &["1", "=$B$6", "=ROUND(B3*$B$4/12,2)", "=B11-C11", "=B3-D11"],
    ]);
    for r in 12..=22 {
        let p = r - 1;
        rows.push(vec![
            format!("=A{}+1", p),
            "=$B$6".to_string(),
            format!("=ROUND(E{}*$B$4/12,2)", p),
            format!("=B{r}-C{r}"),
            format!("=E{}-D{}", p, r),
        ]);
    }
    rows
}

fn sales() -> Vec<Vec<String>> {
    let mut rows = grid(&[&["Region", "Q1", "Q2", "Q3", "Q4", "Total", "Share %"]]);
    let data = [
        ("North", [12500, 14200, 13100, 15800]),
        ("South", [9800, 10400, 11900, 12300]),
        ("East", [15300, 14800, 16200, 17100]),
        ("West", [11200, 12900, 12100, 13600]),
        ("Central", [8700, 9100, 9900, 10800]),
    ];
    for (i, (region, q)) in data.iter().enumerate() {
        let r = i + 2;
        let mut row = vec![region.to_string()];
        row.extend(q.iter().map(|n| n.to_string()));
        row.push(format!("=SUM(B{r}:E{r})"));
        row.push(format!("=ROUND(F{r}/$F$7*100,1)"));
        rows.push(row);
    }
    rows.push(vec![
        "Total".into(),
        "=SUM(B2:B6)".into(),
        "=SUM(C2:C6)".into(),
        "=SUM(D2:D6)".into(),
        "=SUM(E2:E6)".into(),
        "=SUM(F2:F6)".into(),
    ]);
    rows.push(vec![]);
    rows.push(vec!["Best region".into(), "=INDEX(A2:A6,MATCH(MAX(F2:F6),F2:F6,0))".into()]);
    rows.push(vec!["Best quarter".into(), "=INDEX(B1:E1,MATCH(MAX(B7:E7),B7:E7,0))".into()]);
    rows.push(vec!["Growth Q1 to Q4".into(), "=ROUND((E7/B7-1)*100,1)&\"%\"".into()]);
    rows
}

fn grades() -> Vec<Vec<String>> {
    let mut rows = grid(&[&["Student", "Test 1", "Test 2", "Test 3", "Average", "Grade"]]);
    let data = [("Avery", [88, 92, 79]), ("Blake", [72, 65, 80]), ("Casey", [95, 98, 91]), ("Devon", [58, 71, 64]), ("Emery", [83, 77, 89]), ("Finley", [90, 85, 94])];
    for (i, (name, s)) in data.iter().enumerate() {
        let r = i + 2;
        let mut row = vec![name.to_string()];
        row.extend(s.iter().map(|n| n.to_string()));
        row.push(format!("=ROUND(AVERAGE(B{r}:D{r}),1)"));
        row.push(format!("=IF(E{r}>=90,\"A\",IF(E{r}>=80,\"B\",IF(E{r}>=70,\"C\",IF(E{r}>=60,\"D\",\"F\"))))"));
        rows.push(row);
    }
    rows.push(vec![]);
    rows.push(vec![
        "Class average".into(),
        "=ROUND(AVERAGE(B2:B7),1)".into(),
        "=ROUND(AVERAGE(C2:C7),1)".into(),
        "=ROUND(AVERAGE(D2:D7),1)".into(),
        "=ROUND(AVERAGE(E2:E7),1)".into(),
    ]);
    rows.push(vec!["Highest average".into(), "=MAX(E2:E7)".into()]);
    rows
}

pub const TEMPLATES: [Template; 5] = [
    Template { name: "Monthly budget", blurb: "Income, spending and what is left over", color: [33, 115, 70], sheet: "Budget", table: None, rows: budget },
    Template { name: "To-do list", blurb: "Tasks, owners, due dates and progress", color: [43, 87, 154], sheet: "Tasks", table: Some(("Tasks", 0, 0, 4, 5)), rows: todo },
    Template { name: "Loan calculator", blurb: "Monthly payment and the first year's schedule", color: [184, 94, 30], sheet: "Loan", table: None, rows: loan },
    Template { name: "Sales tracker", blurb: "Quarterly sales by region, with totals", color: [128, 57, 123], sheet: "Sales", table: Some(("Sales", 0, 0, 6, 5)), rows: sales },
    Template { name: "Grade book", blurb: "Scores, averages and letter grades", color: [160, 40, 50], sheet: "Grades", table: Some(("Grades", 0, 0, 5, 6)), rows: grades },
];

impl Template {
    /// Replace the open workbook with a new one made from this template.
    pub fn apply(&self, state: &mut AppState) -> Result<(), String> {
        let cells: Vec<(u32, u32, String)> = (self.rows)()
            .into_iter()
            .enumerate()
            .flat_map(|(r, row)| row.into_iter().enumerate().filter(|(_, t)| !t.is_empty()).map(move |(c, t)| (c as u32, r as u32, t)))
            .collect();
        state.new_from_template(self.name, &[(self.sheet, cells)])?;
        if let Some((name, c0, r0, c1, r1)) = self.table {
            state.select_cell(c0, r0);
            state.extend_to(c1, r1);
            state.table_from_selection(name)?;
        }
        state.select_cell(0, 0);
        state.status_message = format!("New workbook from the {} template", self.name.to_lowercase());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use potatosheet::app::CellKind;
    use potatosheet::model::Workbook;

    #[test]
    fn every_template_calculates_without_errors() {
        for t in &TEMPLATES {
            let mut state = AppState::new(Workbook::new(), "Sheet1".to_string());
            t.apply(&mut state).unwrap();
            assert_eq!(state.sheet_name, t.sheet);
            let (cols, rows) = state.used_extent().unwrap();
            for r in 0..=rows {
                for c in 0..=cols {
                    let view = state.cell_view(c, r);
                    assert_ne!(view.kind, CellKind::Error, "{}: {} at ({}, {})", t.name, view.text, c, r);
                }
            }
            assert!(state.dirty);
            assert!(state.file_path.is_none());
        }
    }

    #[test]
    fn template_results() {
        let mut state = AppState::new(Workbook::new(), "Sheet1".to_string());
        TEMPLATES[2].apply(&mut state).unwrap();
        assert_eq!(state.cell_display(1, 5), "1266.71");
        TEMPLATES[3].apply(&mut state).unwrap();
        assert_eq!(state.cell_display(1, 8), "East");
        assert_eq!(state.workbook.tables().len(), 1);
        TEMPLATES[4].apply(&mut state).unwrap();
        assert_eq!(state.cell_display(5, 3), "A");
        TEMPLATES[0].apply(&mut state).unwrap();
        assert_eq!(state.cell_display(1, 6), "3650");
        assert_eq!(state.cell_display(1, 18), "1128");
    }
}
