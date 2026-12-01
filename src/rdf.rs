//! The SPARQL plumbing the benchmark reader and the baseline share.

use std::collections::BTreeMap;

use oxigraph::io::RdfFormat;
use oxigraph::model::Term;
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;

use crate::{Error, Result};

/// An in-memory store holding the Turtle text. Loading gives each blank
/// node a label no other load shares, as Turtle scopes them to the text.
pub(crate) fn load_turtle(turtle: &str) -> Result<Store> {
    let store = Store::new().map_err(Error::rdf)?;
    store
        .load_from_slice(RdfFormat::Turtle, turtle)
        .map_err(Error::rdf)?;
    Ok(store)
}

/// Add every triple in `from` to `to`. Blank nodes keep the labels loading
/// gave them, so two texts that both say `_:b0` do not merge.
pub(crate) fn copy(from: &Store, to: &Store) -> Result<()> {
    let mut adding = to.start_transaction().map_err(Error::rdf)?;
    for quad in from.iter() {
        adding.insert(&quad.map_err(Error::rdf)?);
    }
    adding.commit().map_err(Error::rdf)
}

/// One SPARQL solution, with every IRI and literal flattened to a string.
/// Blank nodes are left out: nothing graded can name one.
pub(crate) struct Row(BTreeMap<String, String>);

impl Row {
    pub(crate) fn get(&self, var: &str) -> Option<String> {
        self.0.get(var).cloned()
    }

    pub(crate) fn require(&self, var: &str) -> Result<String> {
        self.get(var)
            .ok_or_else(|| Error::Rdf(format!("query solution lacks ?{var}")))
    }
}

/// Run a SELECT query and flatten its solutions.
pub(crate) fn select(store: &Store, query: &str) -> Result<Vec<Row>> {
    let results = SparqlEvaluator::new()
        .parse_query(query)
        .map_err(Error::rdf)?
        .on_store(store)
        .execute()
        .map_err(Error::rdf)?;
    let QueryResults::Solutions(solutions) = results else {
        return Err(Error::Rdf("expected a SELECT query".into()));
    };
    let mut rows = Vec::new();
    for solution in solutions {
        let solution = solution.map_err(Error::rdf)?;
        let row = solution
            .iter()
            .filter_map(|(var, term)| {
                let value = match term {
                    Term::NamedNode(n) => n.as_str().to_string(),
                    Term::Literal(l) => l.value().to_string(),
                    _ => return None,
                };
                Some((var.as_str().to_string(), value))
            })
            .collect();
        rows.push(Row(row));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_texts_keep_their_blank_nodes_and_keep_them_apart() {
        // Both texts label a node `_:b0`. Each must still reach its own
        // value through its own nested node, and not the other's.
        let merged = Store::new().unwrap();
        for value in ["one", "two"] {
            let own = load_turtle(&format!(
                "_:b0 <http://example.org/p> [ <http://example.org/q> {value:?} ] ."
            ))
            .unwrap();
            copy(&own, &merged).unwrap();
        }

        let rows = select(
            &merged,
            "SELECT ?v (COUNT(?w) AS ?reached) WHERE {
               ?s <http://example.org/p> ?o . ?o <http://example.org/q> ?v .
               ?s <http://example.org/p> ?o2 . ?o2 <http://example.org/q> ?w
             } GROUP BY ?v ORDER BY ?v",
        )
        .unwrap();

        let reached: Vec<(String, String)> = rows
            .iter()
            .map(|r| (r.require("v").unwrap(), r.require("reached").unwrap()))
            .collect();
        assert_eq!(
            reached,
            [("one".into(), "1".into()), ("two".into(), "1".into())]
        );
    }
}
