use crate::ir::JsExpr;

pub struct Reference {
    pub name: String,
    pub json_path: Option<String>,
}
#[derive(Default)]
pub struct Analysis {
    pub refs: Vec<Reference>,
}

pub fn analyze_code(code: &str) -> Analysis {
    let mut analysis = Analysis::default();
    if let Ok(expr) = super::translate::translate_code(code) {
        analysis.visit(&expr)
    }
    analysis
}
impl Analysis {
    fn visit(&mut self, expr: &JsExpr) {
        use JsExpr::*;
        match expr {
            NodeItem { node, path } | NodeAccessor { node, path, .. } => {
                self.refs.push(Reference {
                    name: node.clone(),
                    json_path: (!path.is_empty()).then(|| path.join(".")),
                })
            }
            NodeExecuted { node } => self.refs.push(Reference {
                name: node.clone(),
                json_path: None,
            }),
            GlobalCall { args, .. } | MathCall { args, .. } | ArrayLit { items: args } => {
                for x in args {
                    self.visit(x)
                }
            }
            JsonCall { arg, .. }
            | ObjectCall { arg, .. }
            | Length { value: arg }
            | Not { value: arg } => self.visit(arg),
            Binary { left, right, .. }
            | Compare { left, right, .. }
            | Logical { left, right, .. }
            | TryOr {
                body: left,
                fallback: right,
            } => {
                self.visit(left);
                self.visit(right)
            }
            Cond { cond, then, els } => {
                self.visit(cond);
                self.visit(then);
                self.visit(els)
            }
            ObjectLit { fields } => {
                for (k, v) in fields {
                    self.visit(k);
                    self.visit(v)
                }
            }
            Literal { .. } | Const { .. } | InputItem { .. } => {}
        }
    }
}
