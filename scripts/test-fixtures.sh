#!/usr/bin/env bash
# Load the fixtures the ignored real-server tests expect (see `browses_real_servers` in
# packages/ui/src/db.rs) into the test containers from CLAUDE.md: nidoran-pg and
# nidoran-my. Safe to run again; it resets the fixtures each time.
#
#   scripts/test-fixtures.sh
#   NIDORAN_TEST_PG=… NIDORAN_TEST_MYSQL=… cargo test -p ui real_servers -- --ignored --test-threads=1
set -euo pipefail

echo "Waiting for the servers…"
for _ in $(seq 1 60); do
    docker exec nidoran-pg pg_isready -U postgres >/dev/null 2>&1 \
        && docker exec nidoran-my mysql -uroot -ppw -e 'select 1' >/dev/null 2>&1 \
        && break
    sleep 2
done

echo "Postgres…"
docker exec nidoran-pg psql -U postgres -tc "select 1 from pg_database where datname = 'analytics'" | grep -q 1 \
    || docker exec nidoran-pg psql -U postgres -qc "create database analytics"
docker exec -i nidoran-pg psql -U postgres -q -v ON_ERROR_STOP=1 postgres <<'SQL'
drop materialized view if exists user_count;
drop view if exists user_names;
drop table if exists users cascade;
drop function if exists touch() cascade;
drop function if exists add(int, int);
drop procedure if exists noop();
drop schema if exists billing cascade;

create table users (id serial primary key, name text);
insert into users (name) select 'u' || g from generate_series(1, 1000) g;
create function touch() returns trigger language plpgsql as $$ begin return new; end $$;
create trigger users_touch before insert on users for each row execute function touch();
create view user_names as select name from users;
create materialized view user_count as select count(*) as n from users;
create function add(a int, b int) returns int language sql as $$ select a + b $$;
create procedure noop() language plpgsql as $$ begin end $$;
create schema billing;
create table billing.invoices (id serial primary key, total numeric);
analyze;
SQL

echo "MySQL…"
docker exec -i nidoran-my mysql -uroot -ppw shop 2>/dev/null <<'SQL'
drop table if exists blobs, fresh, users;
drop view if exists user_names;
drop procedure if exists noop;
drop function if exists add2;
drop event if exists nightly;

create table users (id int auto_increment primary key, name varchar(50)) engine = InnoDB;
insert into users (name) values ('a'), ('b'), ('c');
create trigger users_touch before insert on users for each row set new.name = new.name;
create view user_names as select name from users;
create procedure noop() begin end;
create function add2(a int, b int) returns int deterministic return a + b;
create event nightly on schedule every 1 day do select 1;
analyze table users;
SQL

echo "Fixtures loaded."
