//! Standard library for Axle language.
//!
//! Provides bindings to standard library functions like print, file I/O, etc.

/// Print a value to stdout.
pub fn print(value: &str) {
    println!("{}", value);
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_print_function() {
        print("test");
    }
}
