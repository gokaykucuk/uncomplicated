//! Database queries should not be vulnerable to injection attacks (taint analysis).
//!
//! SQL built from request data or `std::env::args()` (`format!`, `+`, `push_str`) and run by
//! sqlx (`query*`, `raw_sql`, `QueryBuilder::new` / `push`, `Executor` methods), diesel
//! (`sql_query`, `sql`), sea-orm `Statement::from_string`, rusqlite, postgres / tokio-postgres
//! and mysql (`execute`, `query*`, `prepare`...). Parameterized queries with literal SQL are safe.
use crate::prelude::*;
use crate::taint;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const MSG: &str = "Change this code to not construct SQL queries directly from user-controlled data.";

impl RustRule for Rule {
    fn run_once(&self, ctx: &Ctx<'_>) {
        taint::report(ctx, taint::SQL, MSG);
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn axum_sqlx() {
        check(
            "UR1060",
            r#"
use std::collections::HashMap;
use axum::extract::{Path, Query, State};
use sqlx::{Executor, PgPool};

#[derive(Deserialize)]
struct Search {
    name: String,
    page: u32,
    order: Order,
}

#[derive(Deserialize)]
enum Order {
    Asc,
    Desc,
}

async fn by_id(Path(id): Path<String>, State(pool): State<PgPool>) {
    let _ = sqlx::query(&format!("SELECT * FROM users WHERE id = '{}'", id)) // Noncompliant {{Change this code to not construct SQL queries directly from user-controlled data.}}
        .fetch_all(&pool)
        .await;
    let _ = sqlx::query("SELECT * FROM users WHERE id = $1").bind(&id).fetch_all(&pool).await;
    let q = format!("SELECT * FROM users WHERE id = '{id}'");
    let _ = sqlx::query_as::<_, User>(&q).fetch_one(&pool).await; // Noncompliant
    let n: i64 = id.parse().unwrap();
    let _ = sqlx::query(&format!("SELECT * FROM users WHERE id = {n}"));
    let id = id.parse::<i64>().unwrap();
    let _ = sqlx::query(&format!("SELECT * FROM users WHERE id = {}", id));
}

async fn search(Query(s): Query<Search>, State(pool): State<PgPool>) {
    let sql = "SELECT * FROM t WHERE name = '".to_string() + &s.name + "'";
    let _ = pool.execute(sql.as_str()).await; // Noncompliant
    let _ = sqlx::query(&format!("SELECT * FROM t LIMIT 10 OFFSET {}", s.page));
    let _ = sqlx::query(&format!("SELECT * FROM t LIMIT 10 OFFSET {}", s.page * 10));
    let col = match s.name.as_str() {
        "name" => "name",
        _ => "id",
    };
    let _ = sqlx::query(&format!("SELECT * FROM t ORDER BY {col}"));
    let mut qb = sqlx::QueryBuilder::new("SELECT * FROM t WHERE name = ");
    qb.push_bind(&s.name);
    qb.push(" AND tag = ");
    qb.push(&s.name); // Noncompliant
}

async fn raw(Query(params): Query<HashMap<String, String>>, State(pool): State<PgPool>) {
    let name = params.get("name").cloned().unwrap_or_default();
    let mut sql = String::from("SELECT * FROM t WHERE ");
    sql.push_str(&format!("name = '{}'", name));
    let _ = sqlx::query(&sql).execute(&pool).await; // Noncompliant
    if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return;
    }
    let _ = sqlx::query(&format!("SELECT * FROM t WHERE name = '{}'", name));
}

async fn shadowed(Path(name): Path<String>, State(pool): State<PgPool>) {
    let name = "fixed";
    let _ = sqlx::query(&format!("SELECT * FROM t WHERE name = '{name}'"));
}

fn not_a_handler(pool: &PgPool, name: &str) {
    let _ = sqlx::query(&format!("SELECT * FROM t WHERE name = '{name}'"));
}
"#,
        );
    }

    #[test]
    fn actix_and_drivers() {
        check(
            "UR1060",
            r#"
use std::collections::HashMap;
use std::fmt::Write;
use actix_web::{get, post, web, HttpRequest, HttpResponse};

struct NewUser {
    name: String,
}

#[post("/users")]
async fn create(form: web::Form<NewUser>, db: web::Data<Pool>) -> HttpResponse {
    let conn = db.get().unwrap();
    conn.execute(&format!("INSERT INTO users (name) VALUES ('{}')", form.name), []); // Noncompliant
    conn.execute("INSERT INTO users (name) VALUES (?1)", [&form.name]);
    HttpResponse::Ok().finish()
}

async fn by_req(req: HttpRequest, client: web::Data<tokio_postgres::Client>) -> HttpResponse {
    let name = req.match_info().get("name").unwrap();
    client.query(&format!("SELECT * FROM t WHERE n = '{}'", name), &[]).await; // Noncompliant
    diesel::sql_query(format!("DELETE FROM t WHERE n = '{}'", name)); // Noncompliant
    client.query("SELECT * FROM t WHERE n = $1", &[&name]).await;
    HttpResponse::Ok().finish()
}

#[get("/items/{id}/{name}")]
async fn tuples(path: web::Path<(u32, String)>, db: web::Data<Pool>) -> HttpResponse {
    let (id, name) = path.into_inner();
    db.execute(&format!("DELETE FROM t WHERE id = {id}"), []);
    db.execute(&format!("DELETE FROM t WHERE name = '{name}'"), []); // Noncompliant
    HttpResponse::Ok().finish()
}

#[get("/items2/{id}/{name}")]
async fn tuples2(web::Path((id, name)): web::Path<(u32, String)>, db: web::Data<Pool>) -> HttpResponse {
    db.execute(&format!("DELETE FROM t WHERE id = {}", id), []);
    db.execute(&format!("DELETE FROM t WHERE name = '{}'", name), []); // Noncompliant
    HttpResponse::Ok().finish()
}

#[get("/filter")]
async fn filter(q: web::Query<HashMap<String, String>>, db: web::Data<Pool>) -> HttpResponse {
    let cond = q.iter().map(|(k, v)| format!("{k} = '{v}'")).collect::<Vec<_>>().join(" AND ");
    db.execute(&format!("SELECT * FROM t WHERE {cond}"), []); // Noncompliant
    let mut sql = String::new();
    write!(sql, "SELECT * FROM t WHERE a = '{}'", q.get("a").unwrap()).unwrap();
    db.execute(&sql, []); // Noncompliant
    let n = q.get("n").map(|s| s.len()).unwrap_or(0);
    db.execute(&format!("SELECT * FROM t LIMIT {n}"), []);
    HttpResponse::Ok().finish()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let conn = rusqlite::Connection::open("db").unwrap();
    conn.execute(&format!("DELETE FROM t WHERE id = {}", args[1]), []); // Noncompliant
}
"#,
        );
    }
}
